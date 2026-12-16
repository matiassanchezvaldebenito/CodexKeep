using System.Collections.Concurrent;
using System.Diagnostics;
using System.Text;
using System.Text.Json;

namespace CodexMatrix;

internal sealed class BeforeSendException(string message, Exception? inner = null) : InvalidOperationException(message, inner);

internal sealed class ConnectionUnavailableException(string message, Exception cause) : IOException(message, cause);

internal sealed partial class CodexEngine : IDisposable
{
    private readonly object connectionGate = new();
    private readonly Func<bool, ICodexRpc> createRpc;
    private readonly Action<string, Exception> record = Diagnostics.Record;
    private Task<ICodexRpc>? opening;

    public CodexEngine() => createRpc = refresh => new CodexRpc(Notify, RespondAsync, refresh);
    internal CodexEngine(Func<bool, ICodexRpc> factory, Action<string, Exception> diagnostic)
    {
        createRpc = factory;
        record = diagnostic;
    }
    internal int? ServerPid
    {
        get
        {
            lock (connectionGate)
                return connection is { } rpc && !rpc.Closed.IsCancellationRequested ? rpc.ProcessId : null;
        }
    }
    private readonly ConcurrentDictionary<string, ActiveSend> running = new();
    private readonly ConcurrentDictionary<string, ChatInfo> info = new();
    private readonly SemaphoreSlim desktopGate = new(1, 1);
    private readonly ConcurrentDictionary<string, string> paths = new();
    private readonly ConcurrentDictionary<string, (string Marker, long Since)> partial = new();
    private readonly CancellationTokenSource lifetime = new();
    private ICodexRpc? connection;

    public event Action<string, string>? Progress;
    public event Action<string, string>? Status;
    public event Action<string, string>? Warning;
    public event Action<Approval>? ApprovalRequested;
    public event Action<string, string, TaskCompletionSource<string>>? QuestionRequested;

    public string? SessionPath(string id) => paths.TryGetValue(id, out var path) ? path : null;

    // The view model calls this only between reads. Never terminate an active send.
    public void Disconnect()
    {
        lock (connectionGate)
        {
            if (!running.IsEmpty || connection is not { } old) return;
            connection = null;
            opening = null;
            _ = Task.Run(old.Dispose);
        }
    }

    // Only initialization is shared. Canceling one lookup must not cancel the
    // other cards' handshake. A caller never replays a submission here.
    private Task<ICodexRpc> Connect(CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        lock (connectionGate)
        {
            lifetime.Token.ThrowIfCancellationRequested();
            if (connection is { } current && !current.Closed.IsCancellationRequested)
                return Task.FromResult(current);
            if (opening is not { IsCompleted: false })
            {
                var old = connection;
                connection = null;
                opening = Task.Run(async () =>
                {
                    old?.Dispose();
                    return await OpenAsync(lifetime.Token).ConfigureAwait(false);
                });
            }
            return opening.WaitAsync(ct);
        }
    }

    private async Task<ICodexRpc> OpenAsync(CancellationToken ct)
    {
        for (int attempt = 0; ; attempt++)
        {
            ct.ThrowIfCancellationRequested();
            ICodexRpc? candidate = null;
            try
            {
                candidate = createRpc(attempt > 0);
                using var handshake = CancellationTokenSource.CreateLinkedTokenSource(ct);
                handshake.CancelAfter(TimeSpan.FromSeconds(15));
                await candidate.InitializeAsync(handshake.Token).ConfigureAwait(false);
                lock (connectionGate)
                {
                    ct.ThrowIfCancellationRequested();
                    if (candidate.Closed.IsCancellationRequested) throw new EndOfStreamException();
                    return connection = candidate;
                }
            }
            catch (Exception ex)
            {
                candidate?.Dispose();
                ct.ThrowIfCancellationRequested();
                string stage = candidate is null ? "rpc.discover" : "rpc.initialize";
                record(stage, ex);
                if (attempt == 0 && ex is IOException or System.ComponentModel.Win32Exception or
                    UnauthorizedAccessException or TimeoutException or OperationCanceledException or InvalidOperationException)
                {
                    await Task.Delay(500, ct).ConfigureAwait(false);
                    continue;
                }
                throw new ConnectionUnavailableException(ex switch
                {
                    FileNotFoundException => "No se encontró Codex. Comprueba que Codex para Windows esté instalado.",
                    TimeoutException => "Windows tardó demasiado en localizar Codex.",
                    OperationCanceledException => "Codex no respondió al iniciar la conexión.",
                    UnauthorizedAccessException or System.ComponentModel.Win32Exception { NativeErrorCode: 5 } =>
                        "Windows denegó el acceso al iniciar Codex.",
                    CodexRpcException => "Codex rechazó la conexión. Comprueba la versión de Codex.",
                    _ when candidate is null => "Windows no pudo localizar o iniciar Codex. Comprueba la instalación.",
                    _ => "Codex se desconectó durante el inicio. Vuelve a intentarlo."
                }, ex);
            }
        }
    }

    private static string? Text(JsonElement element, string name) =>
        element.ValueKind == JsonValueKind.Object && element.TryGetProperty(name, out var value)
            && value.ValueKind == JsonValueKind.String ? value.GetString() : null;

    private ChatInfo ReadInfo(JsonElement thread)
    {
        string id = thread.GetProperty("id").GetString()!;
        if (Text(thread, "path") is { Length: > 0 } path) paths[id] = path;
        string? title = Text(thread, "name");
        if (string.IsNullOrWhiteSpace(title))
            title = Text(thread, "preview")?.Split('\n', 2)[0].Trim();
        if (string.IsNullOrWhiteSpace(title)) title = "Nuevo chat";
        info.TryGetValue(id, out var existing);
        return info[id] = new ChatInfo(id, title, Text(thread, "cwd") ?? "",
            Text(thread, "model") ?? existing?.Model, Text(thread, "reasoningEffort") ?? existing?.Effort,
            thread.TryGetProperty("gitInfo", out var git) ? Text(git, "branch") : null);
    }

    public async Task<IReadOnlyList<ChatInfo>> ListAsync(string search, CancellationToken ct)
    {
        var rpc = await Connect(ct).ConfigureAwait(false);
        try { return await SearchAsync(rpc, search, ct).ConfigureAwait(false); }
        catch (IOException ex) when (rpc.Closed.IsCancellationRequested && !ct.IsCancellationRequested)
        {
            record("rpc.search", ex);
            var next = await Connect(ct).ConfigureAwait(false);
            return await SearchAsync(next, search, ct).ConfigureAwait(false);
        }
    }

    private async Task<IReadOnlyList<ChatInfo>> SearchAsync(ICodexRpc rpc, string search, CancellationToken ct)
    {
        var matches = new Dictionary<string, ChatInfo>();
        string term = search.Trim();
        bool byFolder = term.Length > 0 && Path.IsPathFullyQualified(term);
        await FindAsync(byFolder || term.Length == 0 ? null : term, byFolder ? term : null, null)
            .ConfigureAwait(false);
        if (term.Length > 0 && !byFolder && matches.Count < 60)
        {
            try
            {
                var projects = await rpc.CallAsync("project/list", new { limit = 100 }, ct).ConfigureAwait(false);
                foreach (var project in projects.GetProperty("data").EnumerateArray())
                {
                    if (Text(project, "name")?.Contains(term, StringComparison.OrdinalIgnoreCase) != true) continue;
                    await FindAsync(null, null, project.GetProperty("id").GetString()).ConfigureAwait(false);
                    if (matches.Count >= 60) break;
                }
            }
            catch (CodexRpcException)
            {
                // Project metadata is optional on older local clients.
            }
        }
        return matches.Values.ToArray();

        async Task FindAsync(string? searchTerm, string? cwd, string? projectId)
        {
            string? cursor = null;
            do
            {
                var query = new Dictionary<string, object?>
                {
                    ["limit"] = 15, ["cursor"] = cursor, ["archived"] = false, ["currentAccountOnly"] = true,
                    ["sortKey"] = "updated_at", ["useStateDbOnly"] = true, ["searchTerm"] = searchTerm,
                    ["cwd"] = cwd
                };
                // An explicit null would restrict the list to unassigned chats.
                if (projectId is not null) query["projectId"] = projectId;
                var page = await rpc.CallAsync("thread/list", query, ct).ConfigureAwait(false);
                foreach (var thread in page.GetProperty("data").EnumerateArray())
                {
                    if (Text(thread, "parentThreadId") is not null || Text(thread, "attachedToThreadId") is not null) continue;
                    var chat = ReadInfo(thread);
                    matches[chat.Id] = chat;
                }
                cursor = Text(page, "nextCursor");
            } while (term.Length > 0 && cursor is not null && matches.Count < 60);
        }
    }

    public async Task<ChatInfo> CreateAsync(string cwd, CancellationToken ct, string? title = null)
    {
        if (!Directory.Exists(cwd)) throw new DirectoryNotFoundException("Selecciona una carpeta existente.");
        var rpc = await Connect(ct).ConfigureAwait(false);
        var result = await rpc.CallAsync("thread/start", new { cwd = Path.GetFullPath(cwd), ephemeral = false }, ct)
            .ConfigureAwait(false);
        // Naming materializes the chat before its first turn, allowing another
        // process to open it without injecting a synthetic user message.
        var chat = ReadInfo(result.GetProperty("thread"));
        string name = title?.Split('\n', 2)[0].Trim() ?? "";
        if (name.Length == 0) name = "Nuevo chat · " + new DirectoryInfo(cwd).Name;
        if (name.Length > 100) name = name[..(char.IsHighSurrogate(name[99]) ? 99 : 100)];
        try
        {
            await rpc.CallAsync("thread/name/set", new { threadId = chat.Id, name }, ct).ConfigureAwait(false);
            return info[chat.Id] = chat with { Title = name, Model = Text(result, "model"), Effort = Text(result, "reasoningEffort") };
        }
        finally { await ReleaseAsync(rpc, chat.Id).ConfigureAwait(false); }
    }

    public async Task<long> UpdatedAsync(string id, CancellationToken ct)
    {
        var rpc = await Connect(ct).ConfigureAwait(false);
        var result = await rpc.CallAsync("thread/read", new { threadId = id, includeTurns = false }, ct)
            .ConfigureAwait(false);
        var thread = result.GetProperty("thread");
        ReadInfo(thread);
        return thread.GetProperty("updatedAt").GetInt64();
    }

    private static async Task<JsonElement[]> Latest(ICodexRpc rpc, string id, int count, CancellationToken ct)
    {
        var results = new List<JsonElement>();
        string? cursor = null;
        do
        {
            JsonElement page;
            try
            {
                page = await rpc.CallAsync("thread/turns/list", new
                {
                    threadId = id, limit = Math.Min(count - results.Count, 25), itemsView = "full",
                    sortDirection = "desc", cursor
                }, ct).ConfigureAwait(false);
            }
            catch (CodexRpcException ex) when (ex.Message.Contains("before first user message", StringComparison.OrdinalIgnoreCase))
            {
                break;
            }
            results.AddRange(page.GetProperty("data").EnumerateArray());
            cursor = Text(page, "nextCursor");
        } while (cursor is not null && results.Count < count);
        return results.ToArray();
    }

    public async Task<ChatHistory> ReadAsync(string id, int turns, CancellationToken ct)
    {
        var rpc = await Connect(ct).ConfigureAwait(false);
        if (!info.ContainsKey(id)) await UpdatedAsync(id, ct).ConfigureAwait(false);
        var latest = await Latest(rpc, id, Math.Max(1, turns), ct).ConfigureAwait(false);
        var messages = new List<ChatMessage>();
        foreach (var turn in latest.Reverse())
        {
            foreach (var item in turn.GetProperty("items").EnumerateArray())
            {
                string? itemId = Text(item, "id");
                if (itemId is null) continue;
                if (Text(item, "type") == "userMessage")
                    messages.Add(new ChatMessage(itemId, "user", UserText(item), Text(item, "clientId")));
                else if (Text(item, "type") == "agentMessage" && Text(item, "text") is { Length: > 0 } text)
                    messages.Add(new ChatMessage(itemId, "assistant", text));
            }
        }
        info.TryGetValue(id, out var chat);
        return new ChatHistory(messages, latest.Length > 0 && StillWriting(id, latest[0]),
            chat?.Model, chat?.Effort);
    }

    // Another writer's on-disk turn can temporarily look interrupted before
    // Desktop persists its completion. Confirm a stable snapshot before failing.
    private bool StillWriting(string id, JsonElement turn)
    {
        string? state = Text(turn, "status");
        if (state != "interrupted")
        {
            partial.TryRemove(id, out _);
            return state == "inProgress";
        }
        var items = turn.GetProperty("items");
        var last = items.EnumerateArray().LastOrDefault();
        string marker = $"{Text(turn, "id")}/{items.GetArrayLength()}/{Text(last, "id")}/{Text(last, "text")?.Length}";
        long now = Environment.TickCount64;
        var snapshot = partial.AddOrUpdate(id, (marker, now), (_, old) =>
            old.Marker == marker ? old : (marker, now));
        return now - snapshot.Since < 15_000;
    }

    private static string UserText(JsonElement item) =>
        string.Join(Environment.NewLine, item.GetProperty("content").EnumerateArray().Select(part =>
            Text(part, "type") switch
            {
                "text" => Text(part, "text"),
                "image" => "[Imagen]",
                "localImage" => "[Imagen: " + Path.GetFileName(Text(part, "path")) + "]",
                _ => Text(part, "name") ?? Text(part, "path")
            }).Where(value => !string.IsNullOrEmpty(value)));

    private static List<object> Inputs(string text, IReadOnlyList<string> files)
    {
        var inputs = new List<object>();
        var body = new StringBuilder(text);
        foreach (string file in files)
        {
            if (!File.Exists(file)) throw new FileNotFoundException("Archivo adjunto no disponible: " + file);
            string path = Path.GetFullPath(file);
            if (Path.GetExtension(path).ToLowerInvariant() is ".png" or ".jpg" or ".jpeg" or ".webp" or ".gif")
                inputs.Add(new { type = "localImage", path });
            else
                body.AppendLine().Append("Archivo local adjunto: ").Append(path);
        }
        if (body.Length > 0) inputs.Insert(0, new { type = "text", text = body.ToString() });
        if (inputs.Count == 0) throw new ArgumentException("Escribe un mensaje o adjunta un archivo.");
        return inputs;
    }

    private sealed class ActiveSend
    {
        public volatile string? TurnId;
        public volatile string? QueuedId;
        public string? ItemId;
        public string Answer = "";
        public bool Submitted;
        public bool RuntimeWarning;
        public readonly CancellationTokenSource Stop = new();
        public void BeginSubmission()
        {
            lock (this)
            {
                if (Stop.IsCancellationRequested) throw new InvalidOperationException("Envío cancelado. Conservamos el borrador.");
                Submitted = true;
            }
        }
        public readonly TaskCompletionSource<JsonElement> Completion =
            new(TaskCreationOptions.RunContinuationsAsynchronously);
    }

    private static async Task ReleaseAsync(ICodexRpc rpc, string id)
    {
        using var release = new CancellationTokenSource(TimeSpan.FromSeconds(10));
        await rpc.CallAsync("thread/unsubscribe", new { threadId = id }, release.Token).ConfigureAwait(false);
        // Unsubscribe acknowledges the request before the writer lock is released.
        while (true)
        {
            var loaded = await rpc.CallAsync("thread/loaded/list", new { limit = 100 }, release.Token).ConfigureAwait(false);
            if (!loaded.GetProperty("data").EnumerateArray().Any(x => x.GetString() == id)) return;
            await Task.Delay(150, release.Token).ConfigureAwait(false);
        }
    }

    private async Task<bool> TryResumeAsync(ICodexRpc rpc, string id, CancellationToken ct)
    {
        JsonElement resumed;
        try
        {
            resumed = await rpc.CallAsync("thread/resume", new { threadId = id, excludeTurns = true }, ct)
                .ConfigureAwait(false);
        }
        catch (CodexRpcException error) when (error.Message.Contains("already has an active writer", StringComparison.OrdinalIgnoreCase))
        {
            return false;
        }
        var thread = resumed.GetProperty("thread");
        if (Text(thread, "id") != id) throw new InvalidDataException("Codex devolvió otra conversación.");
        info[id] = ReadInfo(thread) with { Model = Text(resumed, "model"), Effort = Text(resumed, "reasoningEffort") };
        if (Text(thread.GetProperty("status"), "type") == "active")
            throw new InvalidOperationException("El chat ya está trabajando en Matrix. Espera a que termine.");
        return true;
    }

    private async Task OpenInDesktopAsync(ICodexRpc rpc, string id, ActiveSend send, CancellationToken ct)
    {
        if (!Guid.TryParse(id, out var guid)) throw new InvalidDataException("Identificador de chat inválido.");
        // Serialize only the URI handoff. Other queued and direct turns run in parallel.
        using var opening = CancellationTokenSource.CreateLinkedTokenSource(ct, send.Stop.Token);
        bool acquired = desktopGate.Wait(0);
        try
        {
            if (!acquired)
            {
                await desktopGate.WaitAsync(opening.Token).ConfigureAwait(false);
                acquired = true;
                // Desktop may already have picked up this chat while another one opened.
                if (!await TryResumeAsync(rpc, id, ct).ConfigureAwait(false)) return;
                await ReleaseAsync(rpc, id).ConfigureAwait(false);
            }
            opening.Token.ThrowIfCancellationRequested();
            Status?.Invoke(id, "Abriendo en Codex");
            try
            {
                using var launch = Process.Start(new ProcessStartInfo($"codex://threads/{guid}") { UseShellExecute = true });
            }
            catch (System.ComponentModel.Win32Exception ex)
            {
                throw new InvalidOperationException("Windows no pudo abrir el enlace de Codex. Revisa la instalación de Codex Desktop.", ex);
            }
            long started = Environment.TickCount64;
            do
            {
                await Task.Delay(2000, opening.Token).ConfigureAwait(false);
                if (!await TryResumeAsync(rpc, id, ct).ConfigureAwait(false)) return;
                await ReleaseAsync(rpc, id).ConfigureAwait(false);
            } while (Environment.TickCount64 - started < 25_000);
            throw new InvalidOperationException("Codex no tomó el chat. Revisa si requiere iniciar sesión o actualizarse. No se envió el mensaje.");
        }
        catch (OperationCanceledException) when (send.Stop.IsCancellationRequested)
        {
            throw new InvalidOperationException("Se canceló el envío.");
        }
        finally { if (acquired) desktopGate.Release(); }
    }

    public async Task<SendResult> SendAsync(string id, string text, IReadOnlyList<string> files,
        string clientId, CancellationToken ct, bool desktopOnly = false)
    {
        var send = new ActiveSend();
        if (!running.TryAdd(id, send)) throw new BeforeSendException("Ya hay un envío en curso en este chat.");
        bool ownsThread = false;
        ICodexRpc? rpc = null;
        try
        {
            var input = Inputs(text, files);
            rpc = await Connect(ct).ConfigureAwait(false);
            Status?.Invoke(id, "Conectando");
            ownsThread = await TryResumeAsync(rpc, id, ct).ConfigureAwait(false);
            if (ownsThread && desktopOnly)
            {
                await ReleaseAsync(rpc, id).ConfigureAwait(false);
                ownsThread = false;
                await OpenInDesktopAsync(rpc, id, send, ct).ConfigureAwait(false);
            }
            if (!ownsThread)
                return await EnqueueAsync(rpc, id, input, clientId, send, ct).ConfigureAwait(false);
            Status?.Invoke(id, "Trabajando");
            send.BeginSubmission();
            var result = await rpc.CallAsync("turn/start", new { threadId = id, clientUserMessageId = clientId, input }, ct)
                .ConfigureAwait(false);
            send.TurnId = result.GetProperty("turn").GetProperty("id").GetString();
            using var wait = CancellationTokenSource.CreateLinkedTokenSource(ct, rpc.Closed);
            JsonElement turn;
            try { turn = await send.Completion.Task.WaitAsync(wait.Token).ConfigureAwait(false); }
            catch (OperationCanceledException) when (rpc.Closed.IsCancellationRequested && !ct.IsCancellationRequested)
            {
                throw new IOException("Codex perdió la conexión. Revisa el historial antes de reenviar.");
            }
            return Finish("direct", turn, send.Answer);
        }
        catch (Exception ex) when (!send.Submitted || (ex is CodexRpcException && send.QueuedId is null && send.TurnId is null))
        {
            throw new BeforeSendException(ex.Message, ex);
        }
        finally
        {
            if (ownsThread && rpc is not null && !rpc.Closed.IsCancellationRequested)
            {
                try
                {
                    await ReleaseAsync(rpc, id).ConfigureAwait(false);
                }
                catch (Exception) { Status?.Invoke(id, "Verifica la liberación en Codex"); }
            }
            running.TryRemove(id, out _);
        }
    }

    private static SendResult Finish(string route, JsonElement turn, string fallback)
    {
        if (Text(turn, "status") != "completed")
        {
            string? error = turn.TryGetProperty("error", out var detail) ? Text(detail, "message") : null;
            throw new InvalidOperationException(error ?? (Text(turn, "status") == "interrupted"
                ? "Turno detenido." : "Codex no completó el turno."));
        }
        string? answer = turn.GetProperty("items").EnumerateArray()
            .Where(item => Text(item, "type") == "agentMessage")
            .Select(item => Text(item, "text")).LastOrDefault();
        return new SendResult(route, Text(turn, "id"), answer ?? fallback);
    }

    public async Task<string?> FindQueuedAsync(string id, string clientId, CancellationToken ct)
    {
        var rpc = await Connect(ct).ConfigureAwait(false);
        string? cursor = null;
        do
        {
            var page = await rpc.CallAsync("thread/queue/list", new { threadId = id, cursor }, ct).ConfigureAwait(false);
            foreach (var item in page.GetProperty("data").EnumerateArray())
                if (Text(item, "clientUserMessageId") == clientId) return Text(item, "id");
            cursor = Text(page, "nextCursor");
        } while (cursor != null);
        return null;
    }

    public async Task<bool> WithdrawAsync(string id, string queuedSubmissionId, CancellationToken ct)
    {
        var rpc = await Connect(ct).ConfigureAwait(false);
        var result = await rpc.CallAsync("thread/queue/delete", new { threadId = id, queuedSubmissionId }, ct)
            .ConfigureAwait(false);
        return result.GetProperty("deleted").GetBoolean();
    }

    private async Task<SendResult> EnqueueAsync(ICodexRpc rpc, string id, List<object> input, string clientId,
        ActiveSend send, CancellationToken ct)
    {
        var previous = await Latest(rpc, id, 1, ct).ConfigureAwait(false);
        string? baseline = previous.Length > 0 ? Text(previous[0], "id") : null;
        send.BeginSubmission();
        var result = await rpc.CallAsync("thread/queue/add",
            new { threadId = id, clientUserMessageId = clientId, input }, ct).ConfigureAwait(false);
        var queued = result.GetProperty("queuedSubmission");
        send.QueuedId = queued.GetProperty("id").GetString();
        var expected = queued.GetProperty("input");
        DateTimeOffset? idleSince = null;
        long lastProgress = Environment.TickCount64;
        int itemCount = -1;
        Status?.Invoke(id, "En cola en Codex");
        for (int poll = 1; ; poll++)
        {
            await Task.Delay(poll < 12 ? 1200 : 3000, ct).ConfigureAwait(false);
            if (send.Completion.Task.IsCanceled) throw new BeforeSendException("Mensaje retirado de la cola. Se conservó el borrador.");
            var recent = await Latest(rpc, id, 3, ct).ConfigureAwait(false);
            bool writing = recent.Length > 0 && StillWriting(id, recent[0]);
            foreach (var turn in recent)
            {
                string? turnId = Text(turn, "id");
                if (turnId == baseline) break;
                if (send.TurnId is { } known)
                {
                    if (turnId != known) continue;
                }
                else
                {
                    bool matches = turn.GetProperty("items").EnumerateArray().Any(item =>
                        Text(item, "type") == "userMessage" && (Text(item, "clientId") is { } existingId
                        ? existingId == clientId : SameInput(expected, item.GetProperty("content"))));
                    if (!matches && Text(turn, "clientTurnId") != clientId) continue;
                }
                send.TurnId = turnId;
                int count = turn.GetProperty("items").GetArrayLength();
                if (count != itemCount) { itemCount = count; lastProgress = Environment.TickCount64; }
                var latestMessage = turn.GetProperty("items").EnumerateArray()
                    .LastOrDefault(item => Text(item, "type") == "agentMessage");
                if (Text(latestMessage, "text") is { Length: > 0 } answer && answer != send.Answer)
                {
                    send.Answer = answer;
                    Progress?.Invoke(id, answer);
                }
                bool uncertain = turn.Equals(recent[0]) && Text(turn, "status") == "interrupted"
                    && (!turn.TryGetProperty("completedAt", out var end) || end.ValueKind == JsonValueKind.Null);
                if (uncertain && !writing)
                {
                    // A tool or approval can take minutes without writing new items.
                    // A live owner is stronger evidence than elapsed time.
                    if (await TryResumeAsync(rpc, id, ct).ConfigureAwait(false))
                    {
                        await ReleaseAsync(rpc, id).ConfigureAwait(false);
                        throw new InvalidOperationException("Codex dejó de controlar el chat sin confirmar el resultado. Revisa el historial antes de reenviar.");
                    }
                    partial.TryRemove(id, out _);
                    writing = true;
                }
                if (!(turn.Equals(recent[0]) && writing) && Text(turn, "status") != "inProgress")
                    return Finish("queue", turn, "");
                Status?.Invoke(id, Environment.TickCount64 - lastProgress > 30000
                    ? "Revisar en Codex · sin actividad reciente" : "Trabajando en Codex");
                break;
            }
            if (writing || recent.Any(turn => Text(turn, "status") == "inProgress"))
                idleSince = null;
            else
                idleSince ??= DateTimeOffset.UtcNow;
            if (send.TurnId == null && Environment.TickCount64 - lastProgress > 15000)
                Status?.Invoke(id, "Revisar en Codex · mensaje en cola");
            if (idleSince is not null && DateTimeOffset.UtcNow - idleSince.Value > TimeSpan.FromSeconds(45))
            {
                var page = await rpc.CallAsync("thread/queue/list", new { threadId = id }, ct).ConfigureAwait(false);
                bool isQueued = page.GetProperty("data").EnumerateArray().Any(q => Text(q, "id") == send.QueuedId);
                throw new InvalidOperationException(isQueued
                    ? "El mensaje sigue en la cola de Codex. Abre el chat antes de reenviar."
                    : "No se confirmó el turno en Codex. Comprueba el historial antes de reenviar.");
            }
        }
    }

    // Older rollouts omit clientId. Only compare whole messages after the
    // pre-enqueue boundary, including all image positions and local paths.
    private static bool SameInput(JsonElement expected, JsonElement actual)
    {
        if (expected.GetArrayLength() != actual.GetArrayLength()) return false;
        bool hasText = false;
        bool convertedImage = false;
        for (int i = 0; i < expected.GetArrayLength(); i++)
        {
            string? kind = Text(expected[i], "type");
            string? storedKind = Text(actual[i], "type");
            if (kind == "localImage" && storedKind == "image")
            {
                convertedImage = true;
                continue;
            }
            if (kind != storedKind) return false;
            if (kind == "text")
            {
                hasText = true;
                if (Text(expected[i], "text") != Text(actual[i], "text")) return false;
            }
            else if (kind != "localImage" || Text(expected[i], "path") != Text(actual[i], "path")) return false;
        }
        return !convertedImage || hasText;
    }

    public async Task StopAsync(string id, CancellationToken ct)
    {
        if (!running.TryGetValue(id, out var send))
            throw new InvalidOperationException("Detén el turno desde Codex.");
        lock (send)
        {
            if (!send.Submitted)
            {
                send.Stop.Cancel();
                Status?.Invoke(id, "Cancelando");
                return;
            }
        }
        var rpc = await Connect(ct).ConfigureAwait(false);
        if (send.QueuedId is not null && send.TurnId is null)
        {
            var result = await rpc.CallAsync("thread/queue/delete", new { threadId = id, queuedSubmissionId = send.QueuedId }, ct)
                .ConfigureAwait(false);
            if (!result.GetProperty("deleted").GetBoolean())
                throw new InvalidOperationException("El mensaje ya salió de la cola. Detén el turno desde Codex.");
            send.Completion.TrySetCanceled();
            return;
        }
        if (send.QueuedId is not null) throw new InvalidOperationException("Detén el turno desde Codex.");
        if (send.TurnId is null) throw new InvalidOperationException("Espera a que Codex acepte el envío.");
        await rpc.CallAsync("turn/interrupt", new { threadId = id, turnId = send.TurnId }, ct).ConfigureAwait(false);
    }

    private void Notify(string method, JsonElement data)
    {
        string? id = Text(data, "threadId");
        if (id is null || !running.TryGetValue(id, out var send) || send.QueuedId is not null) return;
        if (method == "turn/completed")
        {
            var turn = data.GetProperty("turn");
            if (send.TurnId is null || Text(turn, "id") == send.TurnId) send.Completion.TrySetResult(turn.Clone());
            return;
        }
        if (send.TurnId is not null && Text(data, "turnId") != send.TurnId) return;
        if (method == "item/agentMessage/delta")
        {
            string? itemId = Text(data, "itemId");
            if (send.ItemId != itemId) send.Answer = "";
            send.ItemId = itemId;
            send.Answer += Text(data, "delta");
            Progress?.Invoke(id, send.Answer);
        }
        else if (method == "item/completed" && data.TryGetProperty("item", out var item)
            && Text(item, "type") == "agentMessage")
        {
            send.Answer = Text(item, "text") ?? "";
            Progress?.Invoke(id, send.Answer);
        }
        else if (method == "item/completed" && !send.RuntimeWarning && data.TryGetProperty("item", out var command)
            && Text(command, "type") == "commandExecution" && Text(command, "status") == "failed"
            && Text(command, "aggregatedOutput")?.Contains("app runtime provisioning service is unavailable",
                StringComparison.OrdinalIgnoreCase) == true)
        {
            send.RuntimeWarning = true;
            Warning?.Invoke(id, "Codex no pudo ejecutar comandos en modo directo. Usa Codex Desktop para tareas con herramientas.");
        }
    }

    public void Dispose()
    {
        lifetime.Cancel();
        ICodexRpc? old;
        lock (connectionGate)
        {
            old = connection;
            connection = null;
            opening = null;
        }
        old?.Dispose();
    }
}
