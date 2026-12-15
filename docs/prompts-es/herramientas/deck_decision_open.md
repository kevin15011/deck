# Abrir una decisión

[Índice](../README.md) · [Fuente](../../../crates/host/assets/session-decision-tools.json#L2) · `deck_decision_open`

**Destinatario** — Lead en una sesión de equipo de Deck.

## Descripción que recibe el modelo

Abre una decisión pendiente de esta sesión. Usa una clave estable por intento de Lead que la origina y un commandId duradero. Las fuentes son antecedentes y no otorgan permiso. relatedTaskIds vincula expresamente tareas delegadas a esta dependencia para continuarlas en el futuro sin interrumpir el trabajo en curso. Una referencia por sí sola nunca vincula ni bloquea la tarea.

**Campos obligatorios** — `commandId`, `key`, `question`, `source`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_decision_open",
  "description": "Open a session-owned unresolved decision. Use a stable key per originating Lead attempt and durable commandId; sources are history, not permission. relatedTaskIds explicitly links delegated tasks to this dependency for future continuation without interrupting running work. A source reference alone never links or gates that task.",
  "inputSchema": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "commandId",
      "key",
      "question",
      "source"
    ],
    "properties": {
      "commandId": {
        "type": "string",
        "minLength": 1,
        "maxLength": 128,
        "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
      },
      "key": {
        "type": "string",
        "minLength": 1,
        "maxLength": 128,
        "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
      },
      "question": {
        "type": "string",
        "minLength": 1,
        "maxLength": 2000,
        "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
      },
      "source": {
        "oneOf": [
          {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "promptId"
            ],
            "properties": {
              "promptId": {
                "type": "string",
                "minLength": 1,
                "maxLength": 128,
                "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
              }
            }
          },
          {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "taskId",
              "attempt"
            ],
            "properties": {
              "taskId": {
                "type": "string",
                "minLength": 1,
                "maxLength": 128,
                "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
              },
              "attempt": {
                "type": "integer",
                "minimum": 1,
                "maximum": 9007199254740991
              }
            }
          }
        ]
      },
      "relatedTaskIds": {
        "type": "array",
        "maxItems": 16,
        "uniqueItems": true,
        "items": {
          "type": "string",
          "minLength": 1,
          "maxLength": 128,
          "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
        }
      },
      "openSpecRef": {
        "type": "string",
        "minLength": 1,
        "maxLength": 512,
        "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
      },
      "previousDecisionId": {
        "type": "string",
        "minLength": 1,
        "maxLength": 128,
        "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
      }
    }
  }
}
```

</details>
