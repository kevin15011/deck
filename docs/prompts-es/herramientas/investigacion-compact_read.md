# Capturar un archivo de Rust

[Índice](../README.md) · [Fuente](../../../crates/host/src/opencode.rs#L1507) · `compact_read`

**Destinatario** — Investigador de OpenCode en el modo de lectura acotada. Requiere la variante con lectura compacta.

## Descripción que recibe el modelo

Captura una sola vez un archivo Rust autorizado en UTF-8 y devuelve opcionalmente una vista de RTK que puede perder información. El original exacto sigue disponible por el identificador de la instantánea. Informa de la pérdida y de la huella. Indica explícitamente el uso de la alternativa.

**Campos obligatorios** — `path`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "compact_read",
  "description": "Capture an authorized UTF-8 Rust file once and return an optional lossy RTK view. Exact original source remains available by snapshot identity. Report loss and hash; fallback is explicit.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "path": {
        "type": "string"
      }
    },
    "required": [
      "path"
    ],
    "additionalProperties": false
  }
}
```

</details>
