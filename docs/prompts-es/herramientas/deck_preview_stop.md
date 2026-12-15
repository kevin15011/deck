# Detener una vista previa

[Índice](../README.md) · [Fuente](../../../crates/host/src/session_mcp/inventory.rs#L142) · `deck_preview_stop`

**Destinatario** — Lead y especialistas, según el catálogo de herramientas que exponga el runner.

## Descripción que recibe el modelo

Detén una vista previa de URL local del proyecto de esta sesión.

**Campos obligatorios** — `id`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_preview_stop",
  "description": "Stop a local URL preview from this session's project.",
  "inputSchema": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "id"
    ],
    "properties": {
      "id": {
        "type": "string"
      }
    }
  },
  "annotations": {
    "destructiveHint": false,
    "openWorldHint": true
  }
}
```

</details>
