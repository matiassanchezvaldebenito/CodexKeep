using System.Collections.ObjectModel;
using System.Diagnostics;
using System.Windows;
using System.Windows.Threading;

namespace CodexMatrix;

internal sealed class MatrixVm : Observable, IDisposable
{
    private readonly WorkspaceStore store;
    private readonly CodexEngine engine = new();
    private readonly CancellationTokenSource lifetime = new();
    private readonly Dispatcher dispatcher = Dispatcher.CurrentDispatcher;
    private readonly DispatcherTimer saveTimer = new() { Interval = TimeSpan.FromMilliseconds(280) };
    private readonly Stack<(ChatCard Card, int Index)> removed = new();
    private string notice = "";
    private bool creating;
    private int operations;
    private long lastUse = Environment.TickCount64;
    private bool sleeping;
    private CancellationToken Token => lifetime.Token;

    public ObservableCollection<ChatCard> Cards { get; } = new();
    public bool HasWork => creating || Cards.Any(x => x.Busy);
    public bool CanUndo => Cards.Count < 6 && removed.Any(x => Find(x.Card.Id) == null);
    public string Notice { get => notice; private set => Change(ref notice, value); }
    public event Action? Attention;
    public event Action<ChatCard>? ReplyReady;
    public void Flush() => Save();
    internal int? ServerPid => engine.ServerPid;
    internal void CaptureMemory() => Diagnostics.Snapshot(ServerPid, Cards.Count, Cards.Sum(c => c.Messages.Count));

    public MatrixVm(WorkspaceStore store)
    {
        this.store = store;
        foreach (var saved in store.Load().DistinctBy(chat => chat.Id))
            Cards.Add(Bind(saved));
        foreach (var card in Cards.Where(c => c.IsNew && c.Uncertain))
        {
            RestoreDraft(card, card.PendingText ?? "", card.PendingFiles);
            ClearPending(card);
        }
        foreach (var saved in store.LoadRemoved().Reverse())
            removed.Push((Bind(saved), Math.Clamp(saved.PreviousIndex ?? 6, 0, 6)));
        foreach (var card in Cards.Where(c => c.HasNext))
        {
            RestoreNext(card);
            Notice = "Se recuperó una instrucción en el borrador. Revísala antes de enviarla.";
        }
        saveTimer.Tick += (_, _) => Save();
        engine.Progress += (id, text) => Post(id, card => card.Streaming = text);
        engine.Status += (id, status) => Post(id, card => card.Status = status);
        engine.Warning += (id, warning) => dispatcher.InvokeAsync(() => Notice = warning);
        engine.ApprovalRequested += request => dispatcher.InvokeAsync(() =>
        {
            var card = Find(request.ThreadId);
            if (card == null || request.Decision.Task.IsCompleted)
            {
                request.Decision.TrySetResult(false);
                return;
            }
            Attention?.Invoke();
            card.Status = "Requiere autorización";
            var decision = MessageBox.Show(Application.Current.MainWindow,
                card.Cwd + Environment.NewLine + Environment.NewLine + request.Description,
                "Autorizar una vez · " + card.Title, MessageBoxButton.YesNo, MessageBoxImage.Question,
                MessageBoxResult.No);
            request.Decision.TrySetResult(decision == MessageBoxResult.Yes);
        });
        engine.QuestionRequested += (id, prompt, result) => dispatcher.InvokeAsync(() =>
        {
            if (result.Task.IsCompleted) return;
            Attention?.Invoke();
            string reply = Microsoft.VisualBasic.Interaction.InputBox(prompt, Find(id)?.Title ?? "Codex Matrix");
            result.TrySetResult(reply);
        });
    }

    public void Start()
    {
        _ = MonitorAsync();
        _ = WatchBranchesAsync();
    }

    private ChatCard? Find(string id) => Cards.FirstOrDefault(c => c.Id == id);
    private void Post(string id, Action<ChatCard> action) => dispatcher.InvokeAsync(() =>
    {
        if (Find(id) is { Busy: true } card) action(card);
    });

    private ChatCard Bind(SavedChat data)
    {
        var card = new ChatCard(data);
        card.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName is nameof(ChatCard.Title) or nameof(ChatCard.Draft) or nameof(ChatCard.DesktopOnly) or nameof(ChatCard.Note)) ScheduleSave();
        };
        card.Files.CollectionChanged += (_, _) => ScheduleSave();
        return card;
    }

    private void ScheduleSave()
    {
        saveTimer.Stop();
        saveTimer.Start();
    }

    private bool Save()
    {
        saveTimer.Stop();
        try
        {
            store.Save(Cards.Select(c => c.Snapshot()).ToArray(),
                removed.Select(x => x.Card.Snapshot() with { PreviousIndex = x.Index }).ToArray());
            return true;
        }
        catch (Exception ex)
        {
            Diagnostics.Record("workspace.save", ex);
            Notice = "No se pudo guardar la matriz. " + ex.Message;
            return false;
        }
    }

    private void BeginUse() { operations++; sleeping = false; }
    private void EndUse() { operations--; lastUse = Environment.TickCount64; }

    public async Task<IReadOnlyList<ChatInfo>> SearchAsync(string search)
    {
        BeginUse();
        try { return await engine.ListAsync(search, Token); }
        finally { EndUse(); }
    }

    public async Task CreateAsync(string cwd)
    {
        if (creating || Cards.Count >= 6) return;
        creating = true;
        try { await AddAsync(new ChatInfo("new:" + Guid.NewGuid(), "Nuevo chat · " + new DirectoryInfo(cwd).Name, cwd)); }
        finally { creating = false; }
    }

    public async Task AddAsync(ChatInfo info)
    {
        if (Find(info.Id) != null || Cards.Count >= 6) return;
        var previous = removed.FirstOrDefault(x => x.Card.Id == info.Id).Card;
        var card = previous ?? Bind(new SavedChat(info.Id, info.Title, info.Cwd, "", [], [],
            null, null, Model: info.Model, Effort: info.Effort));
        Cards.Add(card);
        Notice = "";
        Notify(nameof(CanUndo));
        Save();
        await Task.WhenAll(RefreshAsync(card, force: true), InspectAsync(card));
    }

    public void Move(ChatCard card, int index)
    {
        int from = Cards.IndexOf(card);
        if (from < 0 || index < 0 || index >= Cards.Count) return;
        Cards.Move(from, index);
        Save();
    }

    public void Discard(ChatCard card)
    {
        if (card.Busy || card.Uncertain)
        {
            Notice = "Espera a que termine el envío o revisa su estado antes de descartar.";
            return;
        }
        int index = Cards.IndexOf(card);
        if (index < 0) return;
        removed.Push((card, index));
        card.RefreshVersion++;
        card.Messages.Clear();
        card.LastResult = null;
        card.Initialized = false;
        card.Turns = 4;
        card.Stamp = null;
        if (removed.Count > 20)
        {
            var recent = removed.DistinctBy(x => x.Card.Id).Take(20).Reverse().ToArray();
            removed.Clear();
            foreach (var item in recent) removed.Push(item);
        }
        Cards.RemoveAt(index);
        Notice = "Chat retirado de la matriz";
        Notify(nameof(CanUndo));
        Conflicts();
        Save();
    }

    public void Undo()
    {
        if (!CanUndo) return;
        while (removed.TryPop(out var entry))
        {
            if (Find(entry.Card.Id) != null) continue;
            Cards.Insert(Math.Min(entry.Index, Cards.Count), entry.Card);
            _ = RefreshAsync(entry.Card, true);
            _ = InspectAsync(entry.Card);
            break;
        }
        Notice = "";
        Notify(nameof(CanUndo));
        Conflicts();
        Save();
    }

    public void MarkRead(ChatCard card)
    {
        string? last = card.Messages.LastOrDefault()?.Id;
        if (last == null || last == card.LastReadId) return;
        card.LastReadId = last;
        card.Unread = false;
        ScheduleSave();
    }

    public void OpenCodex(ChatCard card)
    {
        if (card.IsNew) { Notice = "Envía el primer mensaje para abrir este chat en Codex."; return; }
        try
        {
            if (!Guid.TryParse(card.Id, out var id)) throw new InvalidDataException("Identificador inválido.");
            Process.Start(new ProcessStartInfo($"codex://threads/{id}") { UseShellExecute = true });
        }
        catch (Exception ex) { Notice = ex.Message; }
    }

    public void SetRepositories(ChatCard card, string[] paths)
    {
        card.Repositories = paths;
        Save();
        _ = InspectAsync(card);
    }

    private async Task InspectAsync(ChatCard card)
    {
        try
        {
            var repos = card.Repositories;
            var branches = await GitContext.InspectAsync(card.Cwd, repos, Token);
            if (repos != card.Repositories) return;
            card.Branches = branches;
            card.GitLabel = branches.Count == 0 ? card.Cwd :
                string.Join("   ·   ", branches.Select(b => b.Name + " / " + b.Branch));
            Conflicts();
        }
        catch (OperationCanceledException) { }
        catch (Exception ex) { card.GitLabel = ex.Message; }
    }

    private void Conflicts()
    {
        foreach (var c in Cards)
            c.Conflict = Cards.Any(other => other != c && other.Branches.Select(b => b.Root)
                .Intersect(c.Branches.Select(b => b.Root), StringComparer.OrdinalIgnoreCase).Any());
    }

    private async Task WatchBranchesAsync()
    {
        try
        {
            while (!Token.IsCancellationRequested)
            {
                await Task.WhenAll(Cards.ToArray().Select(InspectAsync));
                await Task.Delay(15000, Token);
            }
        }
        catch (OperationCanceledException) { }
    }

    private async Task MonitorAsync()
    {
        try
        {
            long lastSweep = Environment.TickCount64;
            while (!Token.IsCancellationRequested)
            {
                // A long pause invalidates cached freshness. Never replay a turn on wake.
                if (Environment.TickCount64 - lastSweep > 15000)
                {
                    foreach (var card in Cards) { card.CheckedAt = -300000; card.RetryAt = 0; }
                }
                await Task.WhenAll(Cards.ToArray().Select(card => RefreshAsync(card)));
                lastSweep = Environment.TickCount64;
                if (!sleeping && operations == 0 && !HasWork && !Cards.Any(c => c.Running || c.Uncertain)
                    && Environment.TickCount64 - lastUse > 20000)
                {
                    engine.Disconnect();
                    sleeping = true;
                }
                await Task.Delay(3000, Token);
            }
        }
        catch (OperationCanceledException) { }
    }

    public Task MoreAsync(ChatCard card)
    {
        card.Turns += 8;
        return RefreshAsync(card, force: true);
    }

    private (long Size, long Modified)? FileStamp(ChatCard card)
    {
        try
        {
            if (engine.SessionPath(card.Id) is not { Length: > 0 } path || !Path.IsPathFullyQualified(path)) return null;
            var file = new FileInfo(path);
            if (file.Exists) return (file.Length, file.LastWriteTimeUtc.Ticks);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or ArgumentException) { }
        return null;
    }

    private async Task RefreshAsync(ChatCard card, bool force = false)
    {
        if (card.IsNew) { if (!card.Busy) card.Status = "Nuevo chat"; return; }
        if (card.Busy) return;
        if (!force && card.RetryAt > Environment.TickCount64) return;
        int generation = card.Generation;
        var fingerprint = FileStamp(card);
        bool stable = !force && card.Initialized && !card.Running && !card.Uncertain && card.Updated >= 0;
        if (stable && fingerprint != null && fingerprint == card.Stamp &&
            Environment.TickCount64 - card.CheckedAt < 300000) return;
        int revision = ++card.RefreshVersion;
        BeginUse();
        try
        {
            bool Current() => !Token.IsCancellationRequested && revision == card.RefreshVersion &&
                !card.Busy && generation == card.Generation && Cards.Contains(card);
            long stamp = await ReadOnlyAsync(() => engine.UpdatedAsync(card.Id, Token), Current, card, Token);
            if (revision != card.RefreshVersion || card.Busy || generation != card.Generation) return;
            card.CheckedAt = Environment.TickCount64;
            var observed = FileStamp(card);
            if (stable && stamp == card.Updated && fingerprint == card.Stamp && observed == card.Stamp) return;
            var history = await ReadOnlyAsync(() => engine.ReadAsync(card.Id, card.Turns, Token), Current, card, Token);
            if (generation != card.Generation || card.Busy || revision != card.RefreshVersion || !Cards.Contains(card)) return;
            if (card.ReadFailures > 0) Diagnostics.Recovered(Cards.IndexOf(card) + 1, card.ReadFailures);
            card.ReadFailures = 0;
            card.RetryAt = 0;
            card.Stamp = observed;
            card.Updated = stamp;
            card.Running = history.Active;
            card.UpdateModel(history);
            var messages = history.Messages;
            card.HasMore = messages.Count(x => x.Role == "user") >= card.Turns;
            var oldLast = card.Messages.LastOrDefault()?.Id;
            bool wasActive = card.WasActive;
            if (card.MergeHistory(messages))
            {
                var newest = messages.LastOrDefault();
                card.Unread = newest?.Role == "assistant" && newest.Id != card.LastReadId;
            }
            var latest = messages.LastOrDefault();
            if ((card.Initialized || card.LastResult != null) && !history.Active && latest?.Role == "assistant" &&
                (wasActive || latest.Id != oldLast) && latest.Id != card.Notified && card.Unread)
            {
                card.Notified = latest.Id;
                ReplyReady?.Invoke(card);
            }
            card.WasActive = history.Active;
            card.Initialized = true;
            if (card.Uncertain && card.PendingText is { } pending)
            {
                int start = card.Baseline == null ? 0 : messages.ToList().FindIndex(x => x.Id == card.Baseline) + 1;
                if (messages.Any(x => x.Role == "user" && x.ClientId == card.PendingId) ||
                    (pending.Length > 0 && (card.Baseline == null || start > 0) &&
                     messages.Skip(start).Any(x => x.Role == "user" && x.ClientId == null && x.Text == pending)))
                {
                    ClearPending(card);
                    Save();
                }
            }
            card.Status = card.Uncertain ? "Envío sin confirmar" : history.Active ? "Trabajando" : "En espera";
        }
        catch (Exception ex)
        {
            if (Token.IsCancellationRequested || card.Busy || generation != card.Generation ||
                revision != card.RefreshVersion || !Cards.Contains(card)) return;
            card.ReadFailures++;
            if (card.ReadFailures == 1 || card.ReadFailures % 10 == 0)
                Diagnostics.Record("history.read", ex, Cards.IndexOf(card) + 1, card.ReadFailures);
            card.RetryAt = Environment.TickCount64 + Math.Min(30000, 2000L << Math.Min(card.ReadFailures - 1, 4));
            card.Updated = -2;
            card.Status = "Sin conexión · " + ex.Message;
        }
        finally { EndUse(); }
    }

    internal async Task<T> ReadOnlyAsync<T>(Func<Task<T>> read, Func<bool> current, ChatCard card, CancellationToken ct)
    {
        try { return await read(); }
        catch (Exception ex) when ((ex is IOException or TimeoutException) && ex is not ConnectionUnavailableException && current())
        {
            int slot = Cards.IndexOf(card) + 1;
            Diagnostics.Record("history.retry", ex, slot, 1);
            await Task.Delay(500, ct);
            if (!current()) throw;
            var value = await read();
            Diagnostics.Recovered(slot, 1);
            return value;
        }
    }

    private static void ClearPending(ChatCard card)
    {
        card.PendingId = card.PendingText = card.Baseline = null;
        card.PendingFiles = [];
    }

    public async Task ResolvePendingAsync(ChatCard card)
    {
        await RefreshAsync(card, force: true);
        if (!card.Uncertain || card.PendingId is not { } pending) return;
        if (card.Updated == -2) { Notice = "Espera a recuperar la conexión para revisar el envío."; return; }
        BeginUse();
        try
        {
            string? queued = await engine.FindQueuedAsync(card.Id, pending, Token);
            if (card.PendingId != pending) return;
            if (queued != null)
            {
                if (MessageBox.Show(Application.Current.MainWindow,
                    "El mensaje sigue en la cola de Codex. ¿Retirarlo y recuperar el borrador? Si eliges No, se mantendrá en la cola.",
                    card.Title, MessageBoxButton.YesNo, MessageBoxImage.Question, MessageBoxResult.No) != MessageBoxResult.Yes) return;
                if (card.PendingId != pending || !await engine.WithdrawAsync(card.Id, queued, Token))
                {
                    Notice = "El mensaje ya salió de la cola. Comprueba el chat en Codex.";
                    return;
                }
            }
            else if (MessageBox.Show(Application.Current.MainWindow,
                "No aparece en la cola. Revisa el historial en Codex. ¿Recuperar el borrador? Si ya llegó, enviarlo otra vez lo duplicará.",
                card.Title, MessageBoxButton.YesNo, MessageBoxImage.Warning, MessageBoxResult.No) != MessageBoxResult.Yes) return;
        }
        catch (Exception ex) { Diagnostics.Record("queue.check", ex); Notice = ex.Message; return; }
        finally { EndUse(); }
        if (card.PendingId != pending) return;
        RestoreDraft(card, card.PendingText ?? "", card.PendingFiles);
        ClearPending(card);
        card.Status = "Borrador recuperado";
        Save();
    }

    public async Task StopAsync(ChatCard card)
    {
        if (card.HasNext) CancelNext(card);
        try { await engine.StopAsync(card.Id, Token); }
        catch (Exception ex)
        {
            Notice = ex.Message;
            if (ex.Message.Contains("desde Codex")) OpenCodex(card);
        }
    }

    private static void RestoreDraft(ChatCard card, string text, string[] files)
    {
        if (text.Length > 0 && card.Draft != text)
            card.Draft = card.Draft.Length == 0 ? text : text + Environment.NewLine + Environment.NewLine + card.Draft;
        foreach (string path in files)
            if (!card.Files.Contains(path)) card.Files.Add(path);
    }

    private static void RestoreNext(ChatCard card)
    {
        RestoreDraft(card, card.NextText ?? "", card.NextFiles);
        card.NextText = null;
        card.NextFiles = [];
    }

    public void QueueNext(ChatCard card)
    {
        if (!card.Busy || card.HasNext || !Cards.Contains(card) ||
            (string.IsNullOrWhiteSpace(card.Draft) && card.Files.Count == 0)) return;
        card.NextFiles = card.Files.ToArray();
        card.NextText = card.Draft;
        card.Draft = "";
        card.Files.Clear();
        if (!Save()) RestoreNext(card);
    }

    public void CancelNext(ChatCard card)
    {
        if (!card.HasNext) return;
        RestoreNext(card);
        Save();
    }

    public Task SendAsync(ChatCard card)
    {
        if (card.Busy || card.Uncertain || !Cards.Contains(card)) return Task.CompletedTask;
        return SubmitAsync(card, card.Draft, card.Files.ToArray(), false);
    }

    private async Task SubmitAsync(ChatCard card, string draft, string[] files, bool queued)
    {
        if (string.IsNullOrWhiteSpace(draft) && files.Length == 0) return;
        if (files.Any(path => !File.Exists(path)))
        {
            if (queued) CancelNext(card);
            card.Busy = false;
            Notice = "Revisa los adjuntos que ya no están disponibles.";
            return;
        }
        card.Generation++;
        card.Busy = true;
        card.LastResult = null;
        if (queued)
        {
            card.NextText = null;
            card.NextFiles = [];
        }
        else
        {
            card.Draft = "";
            card.Files.Clear();
        }
        card.PendingId = Guid.NewGuid().ToString();
        card.PendingText = draft;
        card.PendingFiles = files;
        card.Baseline = card.Messages.LastOrDefault()?.Id;
        card.Status = "Enviando…";
        Notice = "";
        bool attempted = false;
        bool proceed = false;
        try
        {
            if (card.IsNew)
            {
                // A new, local card cannot have transmitted a turn before it gets a thread ID.
                if (!Save()) throw new BeforeSendException(Notice);
                var chat = await engine.CreateAsync(card.Cwd, Token, card.Title);
                card.Id = chat.Id;
            }
            if (!Save()) throw new BeforeSendException(Notice);
            attempted = true;
            var result = await engine.SendAsync(card.Id, draft, files, card.PendingId!, Token, card.DesktopOnly);
            card.LastResult = result;
            ClearPending(card);
            card.Status = "Respuesta recibida";
            proceed = true;
        }
        catch (Exception ex)
        {
            Diagnostics.Record("turn.send", ex, Cards.IndexOf(card) + 1);
            if (card.HasNext) RestoreNext(card);
            if (!attempted || ex is BeforeSendException)
            {
                RestoreDraft(card, draft, files);
                ClearPending(card);
                card.Status = "No enviado";
            }
            else card.Status = "Revisar envío";
            Notice = card.Title + " · " + ex.Message;
        }
        finally
        {
            card.Streaming = "";
            card.Updated = -1;
            card.Busy = false;
            lastUse = Environment.TickCount64;
            sleeping = false;
            if (!Save()) proceed = false;
        }
        if (proceed && card.HasNext && !Token.IsCancellationRequested)
        {
            await SubmitAsync(card, card.NextText!, card.NextFiles, true);
            return;
        }
        if (card.HasNext) CancelNext(card);
        await RefreshAsync(card, force: true);
    }

    public void Dispose()
    {
        lifetime.Cancel();
        Save();
        engine.Dispose();
    }
}
