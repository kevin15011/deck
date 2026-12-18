# Enumerar vistas previas

[Índice](../README.md) · [Fuente](../../../crates/host/src/session_mcp/inventory.rs#L136) · `deck_preview_list`

**Destinatario** — Lead y especialistas, según el catálogo de herramientas que exponga el runner.

## Descripción que recibe el modelo

Enumera las vistas previas activas de URL locales del proyecto de esta sesión.

**Campos obligatorios** — Ninguno en el esquema base.

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_preview_list",
  "description": "List active local URL previews for this session's project.",
  "inputSchema": {
    "type": "object",
    "additionalProperties": false,
    "properties": {}
  },
  "annotations": {
    "readOnlyHint": true,
    "destructiveHint": false,
    "openWorldHint": false
  }
}
```

</details>
