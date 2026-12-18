# Resolver una decisión

[Índice](../README.md) · [Fuente](../../../crates/host/assets/session-decision-tools.json#L226) · `deck_decision_resolve`

**Destinatario** — Lead en una sesión de equipo de Deck.

## Descripción que recibe el modelo

Responde explícitamente con el mensaje auténtico del usuario admitido en este turno de Lead, posterior a la pregunta. El host verifica la estructura y Lead comprueba el significado. Una autorización solo cubre la acción exacta. Una denegación o respuesta informativa no autoriza trabajo dependiente.

**Campos obligatorios** — `commandId`, `decisionId`, `expectedRevision`, `promptId`, `note`, `disposition`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_decision_resolve",
  "description": "Explicitly answer using this Lead turn's admitted genuine user prompt, newer than the question. Host checks structure; Lead checks meaning. An allow disposition authorizes only its exact action, deny/informational authorizes no dependent work.",
  "inputSchema": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "commandId",
      "decisionId",
      "expectedRevision",
      "promptId",
      "note",
      "disposition"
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
      "promptId": {
        "type": "string",
        "minLength": 1,
        "maxLength": 128,
        "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
      },
      "disposition": {
        "enum": [
          "allow",
          "deny",
          "informational"
        ]
      },
      "action": {
        "type": "string",
        "minLength": 1,
        "maxLength": 160,
        "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
      }
    },
    "allOf": [
      {
        "if": {
          "properties": {
            "disposition": {
              "const": "allow"
            }
          },
          "required": [
            "disposition"
          ]
        },
        "then": {
          "required": [
            "action"
          ]
        }
      }
    ]
  }
}
```

</details>
