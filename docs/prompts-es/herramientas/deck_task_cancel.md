# Cancelar una tarea

[Índice](../README.md) · [Fuente](../../../crates/host/src/session_mcp/inventory.rs#L56) · `deck_task_cancel`

**Destinatario** — Lead en una sesión de equipo de Deck.

## Descripción que recibe el modelo

Cancela una tarea delegada.

**Campos obligatorios** — `taskId`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_task_cancel",
  "description": "Cancel a delegated task.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "taskId": {
        "type": "string"
      }
    },
    "required": [
      "taskId"
    ]
  }
}
```

</details>
