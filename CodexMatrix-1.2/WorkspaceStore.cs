using System.IO;
using System.Security.Cryptography;
using System.Text.Json;

namespace CodexMatrix;

internal sealed class WorkspaceStore
{
    private sealed record Snapshot(int Version, byte[] ProtectedChats);
    private sealed record Workspace(SavedChat[] Active, SavedChat[] Removed);

    private readonly object gate = new();
    private readonly string path;
    private readonly string backup;
    private readonly string temp;
    private bool recovered;

    public WorkspaceStore(string? directory = null)
    {
        directory ??= Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "CodexMatrix", "Data");
        path = Path.Combine(directory, "workspace.json");
        backup = path + ".bak";
        temp = path + ".tmp";
    }

    public IReadOnlyList<SavedChat> Load()
    {
        lock (gate) return LoadWorkspace().Active;
    }

    public IReadOnlyList<SavedChat> LoadRemoved()
    {
        lock (gate) return LoadWorkspace().Removed;
    }

    private Workspace LoadWorkspace()
    {
        // A crash after Flush but before Replace may leave the newest complete snapshot here.
        if (File.Exists(temp) && (!File.Exists(path) ||
            File.GetLastWriteTimeUtc(temp) > File.GetLastWriteTimeUtc(path)))
        {
            try
            {
                _ = Read(temp);
                File.Move(temp, path, overwrite: true);
            }
            catch (InvalidDataException)
            {
                // A partial temp file must not hide a valid committed workspace.
            }
        }
        if (!File.Exists(path) && !File.Exists(backup)) return new([], []);
        try
        {
            var workspace = Read(path);
            recovered = false;
            return workspace;
        }
        catch (Exception error) when (error is InvalidDataException or FileNotFoundException)
        {
            if (!File.Exists(backup)) throw;
            var workspace = Read(backup);
            recovered = true;
            return workspace;
        }
    }

    private static Workspace Read(string file)
    {
        try
        {
            var snapshot = JsonSerializer.Deserialize<Snapshot>(File.ReadAllBytes(file));
            if (snapshot?.ProtectedChats is not { Length: > 0 })
                throw new InvalidDataException("El estado de Matrix está incompleto.");
            if (snapshot.Version is not (1 or 2))
                throw new NotSupportedException("Actualiza Matrix para abrir esta versión del espacio de trabajo.");

            byte[] plain = ProtectedData.Unprotect(snapshot.ProtectedChats, null, DataProtectionScope.CurrentUser);
            try
            {
                var workspace = snapshot.Version == 1
                    ? new Workspace(JsonSerializer.Deserialize<SavedChat[]>(plain)
                        ?? throw new InvalidDataException("Faltan los chats guardados."), [])
                    : JsonSerializer.Deserialize<Workspace>(plain);
                if (workspace?.Active is null || workspace.Removed is null ||
                    workspace.Active.Concat(workspace.Removed).Any(chat => chat is null ||
                        string.IsNullOrWhiteSpace(chat.Id) || chat.Files is null || chat.Repositories is null))
                    throw new InvalidDataException("El estado de los chats está incompleto.");
                if (snapshot.Version == 1)
                {
                    // DesktopOnly was opt-in in 1.0. Upgrade the default for terminal compatibility.
                    return new Workspace(workspace.Active.Select(chat => chat with {
                        DesktopOnly = true,
                        Draft = chat.PendingId != null && chat.Draft == chat.PendingText ? "" : chat.Draft,
                        PendingFiles = chat.PendingId != null ? chat.Files : null,
                        Files = chat.PendingId != null ? [] : chat.Files
                    }).ToArray(), []);
                }
                return workspace;
            }
            finally { CryptographicOperations.ZeroMemory(plain); }
        }
        catch (Exception error) when (error is JsonException or CryptographicException)
        {
            throw new InvalidDataException("No se pudo recuperar el espacio de trabajo de este usuario.", error);
        }
    }

    public void Save(IReadOnlyList<SavedChat> chats)
    {
        lock (gate) Save(chats, LoadWorkspace().Removed);
    }

    public void Save(IReadOnlyList<SavedChat> chats, IReadOnlyList<SavedChat> removed)
    {
        lock (gate)
        {
            var ids = chats.Select(chat => chat.Id).ToHashSet(StringComparer.Ordinal);
            var recent = removed.Where(chat => ids.Add(chat.Id)).Take(20).ToArray();
            // Protect the complete snapshot, including any pending message and attachment paths.
            byte[] plain = JsonSerializer.SerializeToUtf8Bytes(new Workspace(chats.ToArray(), recent));
            byte[] encrypted;
            try { encrypted = ProtectedData.Protect(plain, null, DataProtectionScope.CurrentUser); }
            finally { CryptographicOperations.ZeroMemory(plain); }

            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            using (var stream = new FileStream(temp, FileMode.Create, FileAccess.Write, FileShare.None))
            {
                JsonSerializer.Serialize(stream, new Snapshot(2, encrypted));
                stream.Flush(flushToDisk: true);
            }
            // Never replace a valid recovery copy with the damaged primary file.
            if (File.Exists(path)) File.Replace(temp, path, recovered ? null : backup);
            else File.Move(temp, path);
            recovered = false;
        }
    }
}
