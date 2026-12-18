# Evaluación de afirmaciones con contraejemplos

**Cuándo usar este contenido** — Poner a prueba una afirmación incierta con consecuencias importantes cuando una comprobación habitual deja abiertas varias explicaciones.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="doubt-driven-development"].resources["SKILL.md"].text`
- SHA-256 — `a99a7a6dbe36c7ae7ef5419bb7a9e305b87efdcfe498e7891407c683c2cdd0ec`

## Traducción al español

> Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Poner a prueba una afirmación incierta con consecuencias importantes cuando una comprobación habitual deja abiertas varias explicaciones.

- `name` — `doubt-driven-development`

## Ponga a prueba una afirmación

1. Formule la afirmación y precise el contrato que debe cumplir. Distinga las observaciones de los supuestos.
2. Busque el contraejemplo más sencillo que la refutaría. Pruebe con un caso límite, una operación interrumpida, un actor inesperado o una secuencia de eventos distinta.
3. Compare las explicaciones posibles. Elija una comprobación local autorizada cuyo resultado observable permita distinguirlas. Por ejemplo, si se afirma que es seguro reintentar una operación, considere qué ocurre si se completa una escritura y se pierde la confirmación. Compruebe si repetir la operación puede duplicar el efecto.
4. Registre lo observado, su impacto y la incertidumbre que persiste. Si la evidencia contradice la afirmación, corríjala o limite su alcance. Deténgase cuando haya fundamento suficiente para decidir.

### Revisión independiente

Si otra perspectiva pudiera resolver una duda importante, indique la pregunta concreta. Solo el Lead puede programar una revisión autorizada a través de Deck. Entregue a quien revisa únicamente el artefacto y el contrato mínimos permitidos, sin sugerir un veredicto. Pida un contraejemplo reproducible y su consecuencia. Contraste los hallazgos con la evidencia antes de actuar. No recurra a revisores externos, no exporte el contexto del proyecto ni presente una comprobación propia local como revisión independiente.

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

```text
---
name: doubt-driven-development
description: Challenge a consequential, uncertain claim with counterexamples when a normal check leaves competing explanations.
---

# Challenge a claim

1. State the claim and its contract. Separate observations from assumptions.
2. Identify the smallest counterexample that would disprove it. Try a boundary,
   an interrupted operation, an unexpected actor or a different order of events.
3. Compare competing explanations. Choose an authorized local probe whose
   observable result distinguishes them. For example, if retry is claimed safe,
   consider a committed write followed by a lost acknowledgment. Check whether
   a repeat can produce a second effect.
4. Record the observation, impact and remaining uncertainty. Revise or narrow
   the claim if the evidence contradicts it. Stop when the decision is supported.

## Independent review

If a separate perspective could resolve a material uncertainty, report the
specific question. Only the Lead may schedule authorized review through Deck.
Give a reviewer the minimum permitted artifact and contract without suggesting
a verdict. Request a reproducible counterexample and its consequence. Verify
findings against evidence before acting. Do not launch external reviewers,
export project context or describe a local self-check as independent review.
```

</details>
