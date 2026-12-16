using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Runtime.CompilerServices;

namespace CodexMatrix;

internal abstract class Observable : INotifyPropertyChanged
{
    public event PropertyChangedEventHandler? PropertyChanged;
    protected void Notify([CallerMemberName] string? property = null) =>
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(property));

    protected void Change<T>(ref T field, T value, [CallerMemberName] string? property = null)
    {
        if (EqualityComparer<T>.Default.Equals(field, value)) return;
        field = value;
        Notify(property);
    }
}

internal sealed class ChatCard(SavedChat saved) : Observable
{
    private string title = saved.Title, draft = saved.Draft, gitLabel = saved.Cwd;
    private string status = "Conectando…", streaming = "";
    private string? pendingId = saved.PendingId;
    private bool busy, unread, conflict, running, hasMore;
    public string Id { get; internal set; } = saved.Id;
    public bool IsNew => Id.StartsWith("new:", StringComparison.Ordinal);
    private bool desktopOnly = saved.DesktopOnly;
    private string note = saved.Note;
    public string Note { get => note; set => Change(ref note, value); }
    private string? nextText = saved.NextText;
    public string? NextText { get => nextText; set { Change(ref nextText, value); Notify(nameof(HasNext)); } }
    public bool HasNext => NextText != null;
    public string[] NextFiles { get; set; } = saved.NextFiles ?? [];
    public string[] PendingFiles { get; set; } = saved.PendingFiles ?? [];
    public bool DesktopOnly { get => desktopOnly; set => Change(ref desktopOnly, value); }
    public string Cwd => saved.Cwd;
    public string Title { get => title; set => Change(ref title, value); }
    public string Draft { get => draft; set => Change(ref draft, value); }
    public string GitLabel { get => gitLabel; set => Change(ref gitLabel, value); }
    public string Status { get => status; set {
        if (status == value) return;
        Change(ref status, value);
        Notify(nameof(NeedsReview));
        Notify(nameof(HasError));
    } }
    public bool NeedsReview => Status.StartsWith("Revisar en Codex") || Status is "Requiere autorización" or "Esperando respuesta";
    public bool HasError => Status.StartsWith("Sin conexión") || Status is "No enviado" or "Revisar envío";
    public string Streaming { get => streaming; set => Change(ref streaming, value); }
    public bool Busy { get => busy; set { Change(ref busy, value); Notify(nameof(Uncertain)); } }
    public bool Running { get => running; set => Change(ref running, value); }
    public bool Unread { get => unread; set => Change(ref unread, value); }
    public bool HasMore { get => hasMore; set => Change(ref hasMore, value); }
    public bool Conflict { get => conflict; set => Change(ref conflict, value); }
    public bool Uncertain => !Busy && PendingId != null;
    public string? PendingId { get => pendingId; set { Change(ref pendingId, value); Notify(nameof(Uncertain)); } }
    private string? pendingText = saved.PendingText;
    public string? PendingText { get => pendingText; set => Change(ref pendingText, value); }
    public string? Baseline { get; set; } = saved.Baseline;
    public string? LastReadId { get; set; } = saved.LastReadId;
    public string[] Repositories { get; set; } = saved.Repositories;
    public ObservableCollection<string> Files { get; } = new(saved.Files);
    public ObservableCollection<ChatMessage> Messages { get; } = new();
    public string? Model { get; private set; } = saved.Model;
    public string? Effort { get; private set; } = saved.Effort;
    public string ModelLabel => string.Join(" · ", new[] { Model, Effort }.Where(x => !string.IsNullOrWhiteSpace(x)));
    internal IReadOnlyList<GitBranch> Branches = [];
    internal int Turns = 4;
    internal long Updated = -1;
    internal int Generation;
    internal bool Initialized;
    internal bool WasActive;
    internal string? Notified;
    internal long CheckedAt;
    internal (long Size, long Modified)? Stamp;
    internal int RefreshVersion;
    internal int ReadFailures;
    internal long RetryAt;
    internal bool MergeHistory(IReadOnlyList<ChatMessage> incoming)
    {
        // Keep unchanged controls alive on append, history pagination and moving turn windows.
        int first = 0;
        while (first < Messages.Count && first < incoming.Count && Messages[first] == incoming[first]) first++;
        if (first == Messages.Count && first == incoming.Count) return false;
        if (first == 0 && Messages.Count > 0 && incoming.Count > 0)
        {
            int skip = Messages.IndexOf(incoming[0]);
            for (int i = 0; i < skip; ++i) Messages.RemoveAt(0);
        }
        int suffix = 0;
        while (suffix < Messages.Count - first && suffix < incoming.Count - first &&
            Messages[Messages.Count - 1 - suffix] == incoming[incoming.Count - 1 - suffix]) suffix++;
        int target = incoming.Count - suffix;
        while (Messages.Count - suffix > target) Messages.RemoveAt(Messages.Count - suffix - 1);
        for (int i = first; i < target; i++)
        {
            if (i >= Messages.Count - suffix) Messages.Insert(i, incoming[i]);
            else if (Messages[i] != incoming[i]) Messages[i] = incoming[i];
        }
        return true;
    }
    internal SendResult? LastResult;

    public void UpdateModel(ChatHistory history)
    {
        Model = history.Model ?? Model;
        Effort = history.Effort ?? Effort;
        Notify(nameof(ModelLabel));
    }

    public SavedChat Snapshot() => new(Id, Title, Cwd, Draft, Files.ToArray(), Repositories,
        PendingId, LastReadId, PendingText, Model, Effort, Baseline, DesktopOnly,
        Note, NextText, NextFiles, PendingFiles);
}
