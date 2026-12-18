# Reformular una decisión

[Índice](../README.md) · [Fuente](../../../crates/host/assets/session-decision-tools.json#L108) · `deck_decision_revise`

**Destinatario** — Lead en una sesión de equipo de Deck.

## Descripción que recibe el modelo

Revisa una pregunta pendiente o aplazada, o sustitúyela expresamente con justificación y un reemplazo o referencia explícita al alcance. Ambas acciones requieren un mensaje auténtico del usuario del turno actual posterior a la pregunta, registrado como scopePromptId. Al revisar o sustituir se conservan las dependencias de tareas vinculadas.

**Campos obligatorios** — `commandId`, `decisionId`, `expectedRevision`, `note`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_decision_revise",
  "description": "Revise a pending/deferred question or explicitly supersede with rationale and replacement or explicit scope reference; both require this turn's genuine user prompt newer than the question, recorded as scopePromptId. Existing related task dependencies persist; revising or superseding does not remove them.",
  "inputSchema": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "commandId",
      "decisionId",
      "expectedRevision",
      "note"
    ],
    "properties": {
      "commandId": {
        "type": "string",
        "minLength": 1,
        "maxLength": 128,
        "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
      },
      "decisionId": {
        "type": "string",
        "minLength": 1,
        "maxLength": 128,
        "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
      },
      "expectedRevision": {
        "type": "integer",
        "minimum": 1,
        "maximum": 9007199254740991
      },
      "note": {
        "type": "string",
        "minLength": 1,
        "maxLength": 512,
        "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
      },
      "question": {
        "type": "string",
        "minLength": 1,
        "maxLength": 2000,
        "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
      },
      "state": {
        "const": "superseded"
      },
      "replacementDecisionId": {
        "type": "string",
        "minLength": 1,
        "maxLength": 128,
        "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
      },
      "scopePromptId": {
        "type": "string",
        "minLength": 1,
        "maxLength": 128,
        "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
      }
    },
    "oneOf": [
      {
        "required": [
          "question"
        ],
        "not": {
          "anyOf": [
            {
              "required": [
                "state"
              ]
            },
            {
              "required": [
                "replacementDecisionId"
              ]
            },
            {
              "required": [
                "scopePromptId"
              ]
            }
          ]
        }
      },
      {
        "required": [
          "state"
        ],
        "not": {
          "required": [
            "question"
          ]
        },
        "oneOf": [
          {
            "required": [
              "replacementDecisionId"
            ],
            "not": {
              "required": [
                "scopePromptId"
              ]
            }
          },
          {
            "required": [
              "scopePromptId"
            ],
            "not": {
              "required": [
                "replacementDecisionId"
              ]
            }
          }
        ]
      }
    ]
  }
}
```

</details>
