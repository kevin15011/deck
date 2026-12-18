# Consultar un informe como Lead

[Índice](../README.md) · [Fuente](../../../crates/host/src/session_mcp/inventory.rs#L9) · `deck_task_result`

**Destinatario** — Lead en una sesión de equipo de Deck.

## Descripción que recibe el modelo

Recupera el informe exacto de una tarea terminada. Consultarlo no lo incorpora al trabajo.

**Campos obligatorios** — `taskId`

Otras variantes de la misma herramienta · [miembro-deck_task_result](miembro-deck_task_result.md) · [equipo-deck_task_result](equipo-deck_task_result.md)

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_task_result",
  "description": "Retrieve an exact terminal report; retrieval is not integration.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "taskId": {
        "type": "string"
      },
      "attempt": {
        "type": "integer",
        "minimum": 1
      }
    },
    "required": [
      "taskId"
    ]
  },
  "annotations": {
    "readOnlyHint": true,
    "destructiveHint": false,
    "openWorldHint": false
  }
}
```

</details>
