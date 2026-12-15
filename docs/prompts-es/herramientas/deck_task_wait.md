# Esperar tareas

[Índice](../README.md) · [Fuente](../../../crates/host/src/session_mcp/inventory.rs#L30) · `deck_task_wait`

**Destinatario** — Lead en una sesión de equipo de Deck.

## Descripción que recibe el modelo

Espera las tareas solicitadas durante un máximo de 50 segundos.

**Campos obligatorios** — `taskIds`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_task_wait",
  "description": "Wait for requested tasks for at most 50 seconds.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "taskIds": {
        "type": "array",
        "items": {
          "type": "string"
        },
        "minItems": 1,
        "maxItems": 100
      },
      "timeoutSec": {
        "type": "number",
        "minimum": 0,
        "maximum": 50
      }
    },
    "required": [
      "taskIds"
    ]
  }
}
```

</details>
