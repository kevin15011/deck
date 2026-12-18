# Gestionar un cambio acotado

[Índice](../README.md) · [Fuente](../../../crates/host/src/lifecycle.rs#L184) · `deck_change`

**Destinatario** — Modo de desarrollo con un cambio acotado y revisión independiente.

## Descripción que recibe el modelo

Inspecciona el cambio actual dentro del alcance, pide una revisión independiente, decide sobre una revisión exacta, publica un artefacto permitido o solicita finalizar. El host comprueba la autorización vigente y la evidencia. Rechaza las operaciones no admitidas.

**Campos obligatorios** — `action`, `revision`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_change",
  "description": "Inspect the current scoped change or request independent review, treat an exact review, publish an allowed artifact, or request completion. Host enforces current authority and evidence; unsupported operations are rejected.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "action": {
        "type": "string",
        "enum": [
          "inspect",
          "review",
          "treat",
          "artifact",
          "reconcile",
          "complete"
        ]
      },
      "revision": {
        "type": "integer"
      },
      "review": {
        "type": "string"
      },
      "reason": {
        "type": "string"
      },
      "artifact": {
        "type": "string"
      },
      "expected": {
        "type": [
          "string",
          "null"
        ]
      },
      "body": {
        "type": "string"
      }
    },
    "required": [
      "action",
      "revision"
    ],
    "additionalProperties": false
  }
}
```

</details>
