# Orientar durante la ejecución

[Índice](../README.md) · [Fuente](../../../crates/host/src/session_mcp/inventory.rs#L54) · `deck_task_guide`

**Destinatario** — Lead en una sesión de equipo de Deck.

## Descripción que recibe el modelo

Envía una indicación de Lead dentro del alcance del turno activo exacto de un miembro de Codex o Claude. Usa deck_task_list para identificarlo. El intento debe indicar guidance_open. Si se acepta, la sesión nativa reconoció esa entrada exacta. Si el resultado es desconocido, nunca la repitas. La indicación no modifica la autoridad del miembro.

**Campos obligatorios** — `taskId`, `attemptId`, `threadId`, `expectedTurnId`, `commandId`, `text`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_task_guide",
  "description": "Send in-scope Lead guidance to the exact live Codex or Claude member turn. Use deck_task_list for its identities; the attempt must show guidance_open. Accepted means the member's native session acknowledged that input; guidance never changes the member's authority. Retry an interrupted call only with the same commandId and arguments. An unknown delivery never authorizes replay.",
  "inputSchema": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "taskId",
      "attemptId",
      "threadId",
      "expectedTurnId",
      "commandId",
      "text"
    ],
    "properties": {
      "taskId": {
        "type": "string"
      },
      "attemptId": {
        "type": "string"
      },
      "threadId": {
        "type": "string"
      },
      "expectedTurnId": {
        "type": "string"
      },
      "commandId": {
        "type": "string",
        "format": "uuid"
      },
      "text": {
        "type": "string",
        "minLength": 1,
        "maxLength": 16384
      }
    }
  }
}
```

</details>
