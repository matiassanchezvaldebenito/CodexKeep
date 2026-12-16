using CodexMatrix;
using System;
using System.Collections.Concurrent;
using System.IO;
using System.Linq;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;

internal static class ConnectionChecks
{
    private sealed class OfflineRpc(int number, Task handshake) : ICodexRpc
    {
        private readonly CancellationTokenSource closed = new();
        public CancellationToken Closed => closed.Token;
        public int ProcessId => number;
        public Task InitializeAsync(CancellationToken ct) => handshake.WaitAsync(ct);
        public void Dispose() => closed.Cancel();
        public Task<JsonElement> CallAsync(string method, object parameters, CancellationToken ct)
        {
            ct.ThrowIfCancellationRequested();
            if (method == "thread/read")
            {
                string id = JsonSerializer.SerializeToElement(parameters).GetProperty("threadId").GetString()!;
                return Task.FromResult(JsonSerializer.SerializeToElement(new { thread = new { id, updatedAt = int.Parse(id) } }));
            }
            if (method == "thread/list" && number == 3)
                return Task.FromResult(JsonSerializer.SerializeToElement(new { data = Array.Empty<object>() }));
            if (method == "thread/list" || method == "thread/start")
            {
                Dispose();
                throw new IOException("offline");
            }
            throw new InvalidOperationException("Unexpected operation " + method);
        }
    }

    public static async Task RunAsync()
    {
        var first = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var attempts = new ConcurrentQueue<bool>();
        var log = new ConcurrentQueue<string>();
        using var engine = new CodexEngine(refresh =>
        {
            attempts.Enqueue(refresh);
            return new OfflineRpc(attempts.Count, attempts.Count == 1 ? first.Task : Task.CompletedTask);
        }, (stage, _) => log.Enqueue(stage));
        using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(10));
        using var cancel = new CancellationTokenSource();
        var lookup = engine.ListAsync("", cancel.Token);
        var readers = Enumerable.Range(1, 6).Select(n => engine.UpdatedAsync(n.ToString(), timeout.Token)).ToArray();
        cancel.Cancel();
        try { await lookup; throw new InvalidOperationException("Lookup was not canceled"); }
        catch (OperationCanceledException) { }
        first.SetException(new IOException("offline"));
        long[] stamps = await Task.WhenAll(readers);
        if (!stamps.SequenceEqual(new long[] { 1, 2, 3, 4, 5, 6 }) || engine.ServerPid != 2 ||
            !attempts.SequenceEqual(new[] { false, true }))
            throw new InvalidOperationException("Six readers must share one retry");
        await engine.ListAsync("", timeout.Token);
        if (engine.ServerPid != 3 || !log.SequenceEqual(new[] { "rpc.initialize", "rpc.search" }))
            throw new InvalidOperationException("Search did not recover from a closed transport");
        try { await engine.CreateAsync(Environment.CurrentDirectory, timeout.Token); throw new InvalidOperationException(); }
        catch (IOException) { }
        if (attempts.Count != 3 || engine.ServerPid != null) throw new InvalidOperationException("Replayed a mutation");

        int failures = 0;
        using var unavailable = new CodexEngine(_ => { failures++; throw new FileNotFoundException("sensitive"); }, (_, _) => { });
        try { await unavailable.ListAsync("", timeout.Token); throw new InvalidOperationException(); }
        catch (ConnectionUnavailableException ex) when (failures == 2 && !ex.Message.Contains("sensitive")) { }
    }
}
