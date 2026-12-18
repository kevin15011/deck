# Publicar una vista previa

[Índice](../README.md) · [Fuente](../../../crates/host/src/session_mcp/inventory.rs#L125) · `deck_preview_expose`

**Destinatario** — Lead y especialistas, según el catálogo de herramientas que exponga el runner.

## Descripción que recibe el modelo

Comparte un puerto HTTP local de loopback con dispositivos de la red de Tailscale por HTTPS. Úsalo cuando lo solicite el usuario. La vista previa pertenece al proyecto de esta sesión.

**Campos obligatorios** — `targetPort`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_preview_expose",
  "description": "Share a loopback HTTP port with devices on the tailnet over HTTPS. Use when requested by the user. The preview belongs to this session's project.",
  "inputSchema": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "targetPort"
    ],
    "properties": {
      "targetPort": {
        "type": "integer",
        "minimum": 1024,
        "maximum": 65535
      },
      "label": {
        "type": "string",
        "maxLength": 64
      },
      "path": {
        "type": "string",
        "maxLength": 512
      },
      "rewriteHost": {
        "type": "boolean",
        "default": true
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
