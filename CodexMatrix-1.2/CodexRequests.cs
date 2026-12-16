using System.Text.Json;

namespace CodexMatrix;

internal sealed partial class CodexEngine
{
    private async Task<object> RespondAsync(string method, JsonElement data, CancellationToken ct)
    {
        string id = Text(data, "threadId") ?? "";
        switch (method)
        {
            case "item/commandExecution/requestApproval":
            case "item/fileChange/requestApproval":
            case "item/permissions/requestApproval":
                return await RequestApprovalAsync(method, data, id, ct).ConfigureAwait(false);
            case "item/tool/requestUserInput":
                return await RequestInputAsync(data, id, ct).ConfigureAwait(false);
            case "mcpServer/elicitation/request":
                Status?.Invoke(id, "Solicitud externa rechazada. Continúa en Codex.");
                return new { action = "decline" };
            case "item/tool/call":
                return new
                {
                    success = false,
                    contentItems = new[] { new { type = "inputText", text = "La herramienta requiere Codex Desktop." } }
                };
            default:
                throw new NotSupportedException("Solicitud no admitida por Matrix: " + method);
        }
    }

    private async Task<object> RequestApprovalAsync(string method, JsonElement data, string id, CancellationToken ct)
    {
        var details = new List<string>();
        if (Text(data, "reason") is { Length: > 0 } reason) details.Add(reason);
        if (Text(data, "cwd") is { } cwd) details.Add("Carpeta: " + cwd);
        if (Text(data, "command") is { } command) details.Add("Comando: " + command);
        if (Text(data, "grantRoot") is { } path) details.Add("Permitir cambios en: " + path);
        foreach (string key in new[] { "permissions", "additionalPermissions", "networkApprovalContext" })
        {
            if (data.TryGetProperty(key, out var element) && element.ValueKind == JsonValueKind.Object)
                details.Add(element.GetRawText());
        }
        bool allowed = false;
        if (ApprovalRequested is { } ask && details.Count > 0 && running.ContainsKey(id))
        {
            var decision = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
            Status?.Invoke(id, "Requiere autorización");
            ask(new Approval(id, string.Join(Environment.NewLine, details), decision));
            allowed = await decision.Task.WaitAsync(ct).ConfigureAwait(false);
            Status?.Invoke(id, "Trabajando");
        }
        if (method == "item/permissions/requestApproval")
        {
            object permissions = allowed ? data.GetProperty("permissions") : new { };
            return new { permissions, scope = "turn" };
        }
        return new { decision = allowed ? "accept" : "decline" };
    }

    private async Task<object> RequestInputAsync(JsonElement data, string id, CancellationToken ct)
    {
        var answers = new Dictionary<string, object>();
        foreach (var question in data.GetProperty("questions").EnumerateArray())
        {
            if (QuestionRequested is not { } ask || !running.ContainsKey(id)) break;
            if (question.TryGetProperty("isSecret", out var secret) && secret.ValueKind == JsonValueKind.True)
            {
                Status?.Invoke(id, "Introduce los datos confidenciales desde Codex.");
                continue;
            }
            var parts = new List<string> { question.GetProperty("question").GetString()! };
            if (question.TryGetProperty("options", out var options) && options.ValueKind == JsonValueKind.Array)
            {
                foreach (var option in options.EnumerateArray())
                    parts.Add($"{Text(option, "label")} · {Text(option, "description")}");
            }
            Status?.Invoke(id, "Esperando respuesta");
            var result = new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously);
            ask(id, string.Join(Environment.NewLine, parts), result);
            string value = await result.Task.WaitAsync(ct).ConfigureAwait(false);
            if (!string.IsNullOrWhiteSpace(value))
                answers[question.GetProperty("id").GetString()!] = new { answers = new[] { value } };
        }
        Status?.Invoke(id, "Trabajando");
        return new { answers };
    }
}
