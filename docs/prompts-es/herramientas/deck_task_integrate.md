# Registrar la revisión de Lead

[Índice](../README.md) · [Fuente](../../../crates/host/src/session_mcp/inventory.rs#L57) · `deck_task_integrate`

**Destinatario** — Lead en una sesión de equipo de Deck.

## Descripción que recibe el modelo

Registra la revisión de Lead de un informe final exacto ya recuperado. Adoptar el resultado no equivale a verificarlo de forma independiente.

**Campos obligatorios** — `taskId`, `attempt`, `commandId`, `state`, `note`, `evidenceSeqs`

[Esquema de resolución de hallazgos](../../../crates/host/assets/session-finding-resolution-schema.json)

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_task_integrate",
  "description": "Record Lead review of an exact retrieved terminal report. Adoption is not independent verification.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "taskId": {
        "type": "string"
      },
      "attempt": {
        "type": "integer",
        "minimum": 1
      },
      "commandId": {
        "type": "string"
      },
      "state": {
        "enum": [
          "integrated",
          "blocked",
          "discarded"
        ]
      },
      "note": {
        "type": "string"
      },
      "evidenceSeqs": {
        "type": "array",
        "items": {
          "anyOf": [
            {
              "type": "integer",
              "minimum": 1
            },
            {
              "type": "object",
              "additionalProperties": false,
              "required": [
                "source",
                "store",
                "session",
                "fingerprint",
                "seq"
              ],
              "properties": {
                "source": {
                  "const": "original"
                },
                "store": {
                  "type": "string",
                  "pattern": "^[a-f0-9]{64}$"
                },
                "session": {
                  "type": "string"
                },
                "fingerprint": {
                  "type": "string",
                  "pattern": "^[a-f0-9]{64}$"
                },
                "seq": {
                  "type": "integer",
                  "minimum": 1
                }
              }
            }
          ]
        }
      },
      "findingResolutions": {
        "type": "array",
        "maxItems": 64,
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": [
            "taskId",
            "findingId",
            "state",
            "reason",
            "evidenceSeqs"
          ],
          "properties": {
            "taskId": {
              "type": "string"
            },
            "findingId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 64,
              "pattern": "^[A-Za-z0-9][A-Za-z0-9._:-]*$"
            },
            "state": {
              "enum": [
                "resolved",
                "wontfix",
                "open",
                "blocker"
              ]
            },
            "reason": {
              "type": "string",
              "minLength": 1,
              "maxLength": 512
            },
            "evidenceSeqs": {
              "type": "array",
              "minItems": 1,
              "maxItems": 16,
              "uniqueItems": true,
              "items": {
                "type": "integer",
                "minimum": 1,
                "maximum": 9007199254740991
              }
            }
          }
        }
      }
    },
    "required": [
      "taskId",
      "attempt",
      "commandId",
      "state",
      "note",
      "evidenceSeqs"
    ]
  }
}
```

</details>
