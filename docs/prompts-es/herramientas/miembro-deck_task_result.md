# Consultar un informe como especialista

[Índice](../README.md) · [Fuente](../../../crates/host/src/session_mcp/inventory.rs#L10) · `deck_task_result`

**Destinatario** — Especialista que necesita un informe asignado o un intento propio anterior.

## Descripción que recibe el modelo

Lee el informe exacto de una fuente asignada o de un intento anterior de tu tarea. Esta lectura no autoriza a integrar el resultado.

**Campos obligatorios** — `taskId`, `attempt`

Otras variantes de la misma herramienta · [deck_task_result](deck_task_result.md) · [equipo-deck_task_result](equipo-deck_task_result.md)

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_task_result",
  "description": "Read an exact assigned source report or an earlier attempt of your own task. This read cannot authorize integration.",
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
      "taskId",
      "attempt"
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
