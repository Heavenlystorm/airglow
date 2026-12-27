# Hardware testing invitations

These are drafts for maintainers. Replace the bracketed fields before sharing and get approval for the specific recipient and message. A request never promises a feature, release, purchase or loan agreement.

## Hardware discussion

**Subject** · Help check [exact model and revision] on [Windows or Linux]

> Do you already use [product] with Airglow on [platform]? We want to understand [specific gap]. A failed attempt or partial result helps just as much as a successful test.
>
> Please include the date, product revision, connection, Airglow version and backend if known, what you tried, and what you observed. Describe which channels lit, whether motion reached the last LED and what happened after an ordinary wake or reconnect. Only report experience you already have. Keep active cooling and controller ownership unchanged.
>
> If your version has **Devices → Hardware report**, you can choose one device and review the exact text before copying. The [testing guide](../../docs/HARDWARE_TESTS.md) also has a manual checklist. Remove all personal information, serials, addresses and device paths. Share only information you want to make public. If you consent to local review for compatibility statistics or are available for a follow-up, please say so separately.

## Manufacturer request

**Subject** · Windows and Linux integration questions for [product family]

> Hello [team],
>
> We are checking [specific model, revision and connection] in Airglow, an open-source desktop application. We want to reproduce [specific observed gap] on Windows and Linux. We would like to confirm the supported interface and avoid interfering with other controllers.
>
> Could you share a public protocol reference or developer interface, relevant USB interfaces and product IDs, revision or firmware differences, output limits, and documented behaviour after sleep or reconnect? A driver engineering contact who can review a small reproduction would help.
>
> [Insert one model-specific question below.]
>
> If a loan unit or reference setup is available, could you share the terms, return process and hardware revision for review? Please identify any restrictions on publishing independently measured results or contributing fixes upstream. We can agree on the scope before exchanging hardware or non-public information.
>
> Thank you,
>
> [Maintainer and project link]

## Questions by family

| Recipient | Narrow first question |
| --- | --- |
| Corsair | Which Lighting Node Pro or Core revisions share a product ID? How can the controller, selected port count and fan type be distinguished for LL120 and SP120 RGB Elite kits? Which configuration persists after reconnect? |
| Razer | For the Chroma Addressable RGB Controller, how should an unconfigured header be identified? What per-port and aggregate limits apply, and what should the host expect after a restart? |
| Logitech | For the G213 or G502 HERO, which documented interface identifies the available zones, controls live colour and returns control to firmware? Are there edition-specific differences after wake? |

Choose a product from the [pilot matrix](pilot-matrix.csv) with an unresolved report and a willing test owner. Document what the reply establishes separately from physical results. Lighting support alone cannot establish fan, pump or temperature control.
