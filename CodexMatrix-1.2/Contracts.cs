global using System;
global using System.Collections.Generic;
global using System.IO;
global using System.Linq;
global using System.Threading;
global using System.Threading.Tasks;

namespace CodexMatrix;

internal sealed record ChatInfo(string Id, string Title, string Cwd, string? Model = null,
    string? Effort = null, string? Branch = null);
internal sealed record ChatMessage(string Id, string Role, string Text, string? ClientId = null);
internal sealed record ChatHistory(IReadOnlyList<ChatMessage> Messages, bool Active,
    string? Model = null, string? Effort = null);
internal sealed record SendResult(string Route, string? TurnId, string Answer);
internal sealed record Approval(string ThreadId, string Description, TaskCompletionSource<bool> Decision);
internal sealed record SavedChat(string Id, string Title, string Cwd, string Draft, string[] Files,
    string[] Repositories, string? PendingId, string? LastReadId, string? PendingText = null,
    string? Model = null, string? Effort = null, string? Baseline = null, bool DesktopOnly = true,
    string Note = "", string? NextText = null, string[]? NextFiles = null, string[]? PendingFiles = null,
    int? PreviousIndex = null);
internal sealed record GitBranch(string Root, string Name, string Branch);
