using System.Collections.Concurrent;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Text.Json;

namespace CodexMatrix;

internal sealed class CodexRpcException(string message) : InvalidOperationException(message);

internal interface ICodexRpc : IDisposable
{
    int ProcessId { get; }
    CancellationToken Closed { get; }
    Task InitializeAsync(CancellationToken ct);
    Task<JsonElement> CallAsync(string method, object parameters, CancellationToken ct);
}

// One reader owns stdout. A notification or approval may precede the response to
// turn/start, and any number of other conversations can be running meanwhile.
internal sealed class CodexRpc : ICodexRpc
{
    private static string? cachedExecutable;
    public int ProcessId { get; }
    private readonly Process process;
    private readonly SemaphoreSlim writer = new(1, 1);
    private readonly ConcurrentDictionary<int, TaskCompletionSource<JsonElement>> calls = new();
    private readonly CancellationTokenSource closed = new();
    private readonly Action<string, JsonElement> notify;
    private readonly Func<string, JsonElement, CancellationToken, Task<object>> respond;
    private int nextId;
    private int disposed;
    public CancellationToken Closed => closed.Token;

    public CodexRpc(Action<string, JsonElement> notify,
        Func<string, JsonElement, CancellationToken, Task<object>> respond, bool refresh = false)
    {
        this.notify = notify;
        this.respond = respond;
        var info = new ProcessStartInfo
        {
            FileName = ResolveExecutable(refresh),
            WorkingDirectory = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            StandardInputEncoding = new UTF8Encoding(false),
            StandardOutputEncoding = Encoding.UTF8
        };
        foreach (string arg in new[] { "app-server", "--listen", "stdio://", "-c", "thread_unload_delay_secs=0" })
            info.ArgumentList.Add(arg);
        process = Process.Start(info) ?? throw new IOException("Windows no pudo iniciar Codex.");
        ProcessId = process.Id;
        try { process.BeginErrorReadLine(); }
        catch { Dispose(); throw; }
        Volatile.Write(ref cachedExecutable, info.FileName);
        _ = Task.Run(ReadLoopAsync);
    }

    private static string ResolveExecutable(bool refresh)
    {
        if (!refresh && Volatile.Read(ref cachedExecutable) is string cached && File.Exists(cached)) return cached;
        Volatile.Write(ref cachedExecutable, null);
        // After a Store update the inherited PATH can still name the old package.
        // On retry prefer the currently registered installation.
        if (refresh && FindPackage() is string registered) return registered;
        foreach (string directory in (Environment.GetEnvironmentVariable("PATH") ?? "").Split(Path.PathSeparator))
        {
            string file = Path.Combine(directory.Trim('"'), "codex.exe");
            if (Path.IsPathFullyQualified(file) && File.Exists(file)) return file;
        }
        // A shortcut started by Explorer may lack the PATH inherited from Codex.
        string alias = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "Microsoft", "WindowsApps", "codex.exe");
        if (File.Exists(alias)) return alias;
        if (!refresh && FindPackage() is string bundled) return bundled;
        throw new FileNotFoundException("No se encontró codex.exe. Revisa la instalación de Codex para Windows.");
    }

    private static string? FindPackage()
    {
        string powershell = Path.Combine(Environment.SystemDirectory, "WindowsPowerShell", "v1.0", "powershell.exe");
        var query = new ProcessStartInfo(powershell)
        {
            UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true,
            RedirectStandardError = true
        };
        query.ArgumentList.Add("-NoProfile");
        query.ArgumentList.Add("-NonInteractive");
        query.ArgumentList.Add("-Command");
        query.ArgumentList.Add("(Get-AppxPackage -Name OpenAI.Codex | Select-Object -First 1).InstallLocation");
        using var resolver = Process.Start(query);
        if (resolver is null) return null;
        var output = resolver.StandardOutput.ReadToEndAsync();
        resolver.BeginErrorReadLine();
        if (!resolver.WaitForExit(8000))
        {
            try { resolver.Kill(); } catch (InvalidOperationException) { }
            throw new TimeoutException("Windows tardó demasiado en localizar Codex.");
        }
        if (resolver.ExitCode != 0) throw new IOException("Windows no pudo consultar el paquete de Codex.");
        string root = output.GetAwaiter().GetResult().Trim();
        string bundled = Path.Combine(root, "app", "resources", "codex.exe");
        return Path.IsPathFullyQualified(bundled) && File.Exists(bundled) ? bundled : null;
    }

    public async Task InitializeAsync(CancellationToken ct)
    {
        await CallAsync("initialize", new
        {
            clientInfo = new { name = "codex_matrix", title = "Codex Matrix", version = Diagnostics.Version },
            capabilities = new { experimentalApi = true }
        }, ct).ConfigureAwait(false);
        await WriteAsync(new { method = "initialized" }, ct).ConfigureAwait(false);
    }

    public async Task<JsonElement> CallAsync(string method, object parameters, CancellationToken ct)
    {
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(ct, Closed);
        // Bounds a single protocol exchange, never a model's running turn.
        deadline.CancelAfter(TimeSpan.FromMinutes(2));
        int id = Interlocked.Increment(ref nextId);
        var reply = new TaskCompletionSource<JsonElement>(TaskCreationOptions.RunContinuationsAsynchronously);
        calls[id] = reply;
        try
        {
            await WriteAsync(new { id, method, @params = parameters }, deadline.Token).ConfigureAwait(false);
            return await reply.Task.WaitAsync(deadline.Token).ConfigureAwait(false);
        }
        catch (CodexRpcException ex) when (ex.Message.Contains("method not found", StringComparison.OrdinalIgnoreCase)
            || ex.Message.Contains("unknown variant", StringComparison.OrdinalIgnoreCase)
            || ex.Message.Contains("unknown method", StringComparison.OrdinalIgnoreCase))
        {
            throw new CodexRpcException($"La versión instalada de Codex no admite {method}. Actualiza Codex y reinicia Matrix.");
        }
        catch (OperationCanceledException ex) when (!ct.IsCancellationRequested)
        {
            throw new IOException(Closed.IsCancellationRequested
                ? "Se perdió la conexión con Codex. Comprueba el historial antes de reenviar."
                : $"Codex no confirmó {method} a tiempo. Comprueba el historial antes de reenviar.", ex);
        }
        finally { calls.TryRemove(id, out _); }
    }

    private async Task WriteAsync(object payload, CancellationToken ct)
    {
        string line = JsonSerializer.Serialize(payload);
        await writer.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await process.StandardInput.WriteLineAsync(line.AsMemory(), ct).ConfigureAwait(false);
            await process.StandardInput.FlushAsync(ct).ConfigureAwait(false);
        }
        catch (Exception ex) when (ex is IOException or InvalidOperationException)
        {
            closed.Cancel();
            throw new IOException("Se interrumpió la comunicación con Codex. Verifica el historial antes de reenviar.", ex);
        }
        finally { writer.Release(); }
    }

    private async Task ReadLoopAsync()
    {
        try
        {
            while (await process.StandardOutput.ReadLineAsync(Closed).ConfigureAwait(false) is { } line)
            {
                using var doc = JsonDocument.Parse(line);
                var root = doc.RootElement;
                bool hasId = root.TryGetProperty("id", out var id);
                if (root.TryGetProperty("method", out var method))
                {
                    var data = root.TryGetProperty("params", out var p) ? p : default;
                    string name = method.GetString()!;
                    if (hasId) _ = RespondAsync(id.Clone(), name, data.Clone());
                    else notify(name, data);
                    continue;
                }
                if (!hasId || id.ValueKind != JsonValueKind.Number || !calls.TryGetValue(id.GetInt32(), out var call))
                    continue;
                if (root.TryGetProperty("error", out var error))
                    call.TrySetException(new CodexRpcException(error.GetProperty("message").GetString() ?? "Error de Codex."));
                else
                    call.TrySetResult(root.GetProperty("result").Clone());
            }
        }
        catch (Exception ex) when (ex is IOException or OperationCanceledException or JsonException or InvalidOperationException or KeyNotFoundException)
        {
            if (!Closed.IsCancellationRequested) Diagnostics.Record("rpc.receive", ex);
        }
        finally { closed.Cancel(); }
    }

    private async Task RespondAsync(JsonElement id, string method, JsonElement data)
    {
        object response;
        try
        {
            var result = await respond(method, data, Closed).ConfigureAwait(false);
            response = new { id, result };
        }
        catch (Exception ex) when (!Closed.IsCancellationRequested)
        {
            response = new { id, error = new { code = -32601, message = ex.Message } };
        }
        catch (Exception) when (Closed.IsCancellationRequested) { return; }
        try { await WriteAsync(response, Closed).ConfigureAwait(false); }
        catch (Exception ex) when (ex is IOException or OperationCanceledException or InvalidOperationException)
        {
            closed.Cancel();
        }
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0) return;
        closed.Cancel();
        try
        {
            try { process.StandardInput.Close(); }
            catch (IOException) { } // The peer may have already closed stdin.
            if (!process.HasExited && !process.WaitForExit(1200)) process.Kill(entireProcessTree: true);
        }
        catch (InvalidOperationException) { }
        catch (System.ComponentModel.Win32Exception ex) { Diagnostics.Record("rpc.close", ex); }
        finally { process.Dispose(); }
    }
}
