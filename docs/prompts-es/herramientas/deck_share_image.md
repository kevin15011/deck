# Compartir una captura

[Índice](../README.md) · [Fuente](../../../crates/host/src/session_mcp/inventory.rs#L55) · `deck_share_image`

**Destinatario** — Lead en una sesión de equipo de Deck.

## Descripción que recibe el modelo

Comparte en la respuesta actual de Lead una captura PNG, JPEG o WebP con una ruta relativa al proyecto. Usa un requestId único y reutilízalo con los mismos argumentos si reintentas.

**Campos obligatorios** — `path`, `requestId`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_share_image",
  "description": "Share a project-relative PNG, JPEG or WebP screenshot in the current Lead reply. Use a unique requestId, and reuse it with the same arguments when retrying.",
  "inputSchema": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "path",
      "requestId"
    ],
    "properties": {
      "path": {
        "type": "string",
        "minLength": 1,
        "maxLength": 4096
      },
      "caption": {
        "type": "string",
        "maxLength": 4096
      },
      "requestId": {
        "type": "string",
        "minLength": 1,
        "maxLength": 128
      }
    }
  },
  "annotations": {
    "destructiveHint": false,
    "openWorldHint": false
  }
}
```

</details>
