# Leer dentro del alcance

[Índice](../README.md) · [Fuente](../../../crates/host/src/opencode.rs#L1501) · `read`

**Destinatario** — Investigador de OpenCode en el modo de lectura acotada.

## Descripción que recibe el modelo

Lee un archivo UTF-8 de tamaño acotado o enumera un directorio del alcance asignado. Se rechazan enlaces simbólicos y recorridos que escapen del alcance.

**Campos obligatorios** — `path`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "read",
  "description": "Read a bounded UTF-8 file or list a directory within the assigned scope. Symlinks and traversal denied.",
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
