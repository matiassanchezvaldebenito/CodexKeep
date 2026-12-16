using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Text;

namespace CodexMatrix;

internal static class GitContext
{
    public static async Task<IReadOnlyList<GitBranch>> InspectAsync(string cwd,
        IReadOnlyList<string> repositories, CancellationToken ct)
    {
        bool automatic = repositories.Count == 0;
        IReadOnlyList<string> folders = automatic ? [cwd] : repositories;
        var checkouts = new Dictionary<string, GitBranch>(StringComparer.OrdinalIgnoreCase);
        foreach (string folder in folders.Distinct(StringComparer.OrdinalIgnoreCase))
        {
            ct.ThrowIfCancellationRequested();
            if (string.IsNullOrWhiteSpace(folder)) continue;
            GitBranch? branch = await InspectFolderAsync(folder, ct).ConfigureAwait(false);
            if (branch is null && !automatic)
                branch = new GitBranch(folder, Path.GetFileName(Path.TrimEndingDirectorySeparator(folder)), "No disponible");
            if (branch is not null) checkouts.TryAdd(branch.Root, branch);
        }
        return checkouts.Values.ToArray();
    }

    private static async Task<GitBranch?> InspectFolderAsync(string folder, CancellationToken ct)
    {
        if (!Directory.Exists(folder)) return null;
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(ct);
        timeout.CancelAfter(TimeSpan.FromSeconds(5));
        try
        {
            // The checkout root, unlike the common Git directory, is distinct for each worktree.
            var head = await GitAsync(folder, timeout.Token, "rev-parse", "--show-toplevel", "--abbrev-ref", "HEAD")
                .ConfigureAwait(false);
            string[] lines = head.Output.Split('\n', StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries);
            if (lines.Length == 0 || !Path.IsPathFullyQualified(lines[0])) return null;
            string root = Path.TrimEndingDirectorySeparator(Path.GetFullPath(lines[0]));
            string name = Path.GetFileName(root);
            if (!head.Success || lines.Length < 2)
            {
                // Git can report an unborn branch before there is a first commit.
                var symbolic = await GitAsync(root, timeout.Token, "symbolic-ref", "--short", "-q", "HEAD")
                    .ConfigureAwait(false);
                if (!symbolic.Success) return null;
                return new GitBranch(root, name, symbolic.Output);
            }
            if (lines[1] != "HEAD") return new GitBranch(root, name, lines[1]);
            var commit = await GitAsync(root, timeout.Token, "rev-parse", "--short", "HEAD").ConfigureAwait(false);
            return new GitBranch(root, name, commit.Success ? $"Sin rama · {commit.Output}" : "Sin rama");
        }
        catch (OperationCanceledException) when (!ct.IsCancellationRequested) { return null; }
        catch (Exception ex) when (ex is Win32Exception or IOException or UnauthorizedAccessException) { return null; }
    }

    private static async Task<(bool Success, string Output)> GitAsync(string folder, CancellationToken ct,
        params string[] arguments)
    {
        var start = new ProcessStartInfo("git.exe")
        {
            CreateNoWindow = true,
            UseShellExecute = false,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            StandardOutputEncoding = Encoding.UTF8
        };
        start.ArgumentList.Add("-C");
        start.ArgumentList.Add(folder);
        foreach (string argument in arguments) start.ArgumentList.Add(argument);
        start.Environment.Remove("GIT_DIR");
        start.Environment.Remove("GIT_WORK_TREE");
        start.Environment["GIT_OPTIONAL_LOCKS"] = "0";
        using var process = Process.Start(start) ?? throw new IOException("No se pudo iniciar Git.");
        var stdout = process.StandardOutput.ReadToEndAsync(ct);
        var stderr = process.StandardError.ReadToEndAsync(ct);
        try
        {
            await process.WaitForExitAsync(ct).ConfigureAwait(false);
            await stderr.ConfigureAwait(false);
            return (process.ExitCode == 0, (await stdout.ConfigureAwait(false)).Trim());
        }
        catch (OperationCanceledException)
        {
            if (!process.HasExited) process.Kill();
            throw;
        }
    }
}
