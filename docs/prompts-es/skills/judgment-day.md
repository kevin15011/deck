# Revisión doble e independiente

**Cuándo usar este contenido** — Sintetizar dos revisiones independientes de un objeto concreto cuando el usuario pida «Judgment Day», «dual review» o «juzgar».

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="judgment-day"].resources["SKILL.md"].text`
- SHA-256 — `5dedaa28885c26f498f2c8f34488226f36664ab26365a67554756dfa4e5f136d`

## Traducción al español

> Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Sintetizar dos revisiones independientes de un objeto concreto cuando el usuario pida «Judgment Day», «dual review» o «juzgar».

- `name` — `judgment-day`
- `license` — `Apache-2.0`
- `metadata` — `{"author": "gentleman-programming", "version": "1.4"}`

## Veredictos independientes

Confirme qué se revisa, la versión candidata y los criterios. Solo el Lead puede asignar revisores mediante una delegación autorizada. Los miembros evalúan localmente la evidencia asignada. Entregue a ambos revisores el mismo contrato y la misma versión candidata sin revelarles las conclusiones del otro. Si falta un veredicto o los datos evaluados difieren, informe que la revisión está incompleta y no conceda la aprobación.

Pida a cada revisor que indique para cada hallazgo su ubicación, la condición que lo desencadena, el efecto observado o previsto, la evidencia que lo respalda y su gravedad.

- Los hallazgos críticos impiden cumplir el contrato o ponen en riesgo la seguridad, la autoridad o los datos.
- Una advertencia exige que el fallo pueda producirse durante el uso previsto. Clasifique las inquietudes especulativas y las mejoras opcionales como información.
- Cuando haya acuerdo, compruébelo en la fuente o con una verificación específica. Si hay desacuerdo, aísle el supuesto en disputa. Al comparar alternativas, invierta el orden de presentación e investigue cualquier cambio de veredicto antes de decidir.

Informe de la versión candidata, ambos veredictos, los hallazgos confirmados y las discrepancias pendientes. Eleve los riesgos importantes sin resolver. Apruebe solo cuando ambas revisiones estén completas y no queden impedimentos. Pregunte antes de corregir problemas confirmados. Tras una corrección autorizada, identifique qué hallazgos y evidencias deben reevaluarse. Deje al Lead la programación de revisiones posteriores.

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

```text
---
name: judgment-day
description: Synthesize two independent reviews of a specific target when the user requests Judgment Day, dual review or juzgar.
license: Apache-2.0
metadata:
  author: gentleman-programming
  version: "1.4"
---

# Independent verdicts

Confirm the target, candidate and criteria. Only the Lead may schedule judges
using authorized delegation. Members evaluate assigned evidence locally.
Give both judges the same contract and candidate without the other's conclusions.
If either verdict is missing or refers to different inputs, report incomplete
review and withhold approval.

Ask each judge for a location, triggering condition, observed or predicted
effect, supporting evidence and severity for each finding.

- Critical findings block the contract or put safety, authority or data at risk.
- Warnings require a reachable failure in intended use. Label speculative
  concerns and optional improvements as information.
- Check agreement against source or a focused probe. For disagreement, isolate
  the disputed assumption. When comparing alternatives, reverse presentation
  order and investigate a changed verdict before deciding.

Report the candidate, both verdicts, confirmed findings and unresolved disputes.
Escalate unresolved material risks. Approve only when both reviews are complete
and no blocking issue remains. Ask before fixing confirmed issues. After an
authorized fix, identify which findings and evidence need reassessment. Leave
further scheduling to the Lead.
```

</details>
