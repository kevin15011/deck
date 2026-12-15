# Recuperar una captura

[Índice](../README.md) · [Fuente](../../../crates/host/src/opencode.rs#L1508) · `read_snapshot`

**Destinatario** — Investigador de OpenCode en el modo de lectura acotada. Requiere la variante con lectura compacta.

## Descripción que recibe el modelo

Recupera los bytes originales exactos y la procedencia de una instantánea de este intento sin volver a leer el archivo del proyecto.

**Campos obligatorios** — `snapshot_id`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "read_snapshot",
  "description": "Retrieve the exact originally captured bytes and provenance of a snapshot from this attempt. Does not reread the project file.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "snapshot_id": {
        "type": "string"
      }
    },
    "required": [
      "snapshot_id"
    ],
    "additionalProperties": false
  }
}
```

</details>
