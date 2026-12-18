# Solicitar permiso

[Índice](../README.md) · [Fuente](../../../crates/host/src/session_mcp/inventory.rs#L22) · `deck_approve`

**Destinatario** — Lead y especialistas, según el catálogo de herramientas que exponga el runner.

## Descripción que recibe el modelo

Transmite una solicitud de permiso al usuario. La herramienta no puede aprobarla por sí sola.

**Campos obligatorios** — `tool_name`, `input`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_approve",
  "description": "Relay a permission request to the user; this tool cannot self-approve.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "tool_name": {
        "type": "string"
      },
      "input": {
        "type": "object"
      },
      "tool_use_id": {
        "type": "string"
      }
    },
    "required": [
      "tool_name",
      "input"
    ]
  }
}
```

</details>
