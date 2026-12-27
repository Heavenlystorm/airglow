# Sources for component LED counts

The 2026-12-27 review adds 44 fans and nine strips or underglow modules to the app’s component catalog, stored in `hardware/components.json` in the source repository. It also corrects the Riing Trio 20 count, removes an unsupported Riing Quad 20 entry and clarifies three Phanteks model names. The resulting catalog contains 81 profiles. Website releases use a separate reviewed snapshot.

## Reading a profile

`leds` counts the addressable positions for **one** named fan, strip or module. A fan in a three-pack has the same count as the matching single fan. Check the exact variant before selecting a profile. For example, an NZXT F120 RGB Duo has 20 positions and a similarly named F120 RGB Core has eight.

For each addition, the source must establish individually controlled LEDs, a channel allocation per component, or the count for a specific addressable profile with documented per-LED control. An LED total on a box alone is insufficient. Product codes in `aliases` identify a particular component. They do not identify a USB controller.

These counts describe lighting only. They provide no evidence of detection, fan speed control, platform compatibility or a successful physical test. Every new row has `controller: null` and `wiring: "unknown"`. Confirm how your hub or splitter routes the signal before multiplying a count by the number of components. A repeated signal can light several fans with a single fan’s worth of addresses.

`ring` and `strip` are approximate shapes. A hub, a pair of loops and a fan with multiple lighting zones can all have a ring preview. None of the reviewed sources establishes the full physical order and coordinates needed for an exact `layout`.

## Existing profile review

Of the original 29 entries, 27 had a matching count in their cited source. The direct specifications for [Corsair LL120 RGB](https://www.corsair.com/ww/en/p/case-fans/co-9050072-ww/ll120-rgb-120mm-dual-light-loop-rgb-led-pwm-fan-3-fan-pack-with-lighting-node-pro-co-9050072-ww), [Corsair SP120 RGB Elite](https://www.corsair.com/ww/en/p/case-fans/co-9050109-ww/icue-sp120-rgb-elite-performance-120mm-pwm-fan-triple-pack-with-lighting-node-core-co-9050109-ww) and [ARCTIC P12 PWM PST A-RGB](https://arctic.de/en/P12-PWM-PST-A-RGB) confirm 16, eight and 12 positions per fan, respectively. The [OpenRGB channel sizing table](https://openrgb.org/resize.html) confirms 24 further counts. The following cases merit care.

- **Thermaltake Riing Trio 20.** The [200 mm model CL-F083-PL20SW-A](https://thermaltake.com/products/riing-trio-20-rgb-case-fan-tt-premium-edition) has 60 positions across three rings. The front and rear each have 24 and the center has 12. The 120 and 140 mm versions use 30. The former 30-position entry for the 200 mm fan was incorrect. The [pinned Riing Trio driver](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/ThermaltakeRiingController/ThermaltakeRiingTrioController/RGBController_ThermaltakeRiingTrio.cpp#L78-L85) caps a zone at 54 positions. A single zone on that path cannot cover all 60. Respect the detected controller’s limit.
- **Thermaltake Riing Quad.** The cited table and [Thermaltake’s Quad announcement](https://thermaltake.com/blogs/news/thermaltake-new-riing-quad-12-14-black-and-white-radiator-fans-and-neonmaker-light-editing-software) document 54 positions on the 120 and 140 mm fans. Neither supports a Quad 20 profile. The unsubstantiated record was removed.
- **Lian Li UNI FAN SL120 and SL140.** [Lian Li](https://lian-li.com/product/uni-fan-sl/) specifies 16 LEDs on each side, 32 in total. The [pinned SL controller](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/LianLiController/LianLiUniHubSLController/LianLiUniHubSLController.h#L27-L30) assigns 16 signal positions per fan, matching OpenRGB’s sizing table. This count covers the original SL series only.
- **Phanteks Neon.** [The manufacturer’s SKU table](https://phanteks.com/product/neon-drgb-black/) distinguishes the 400 mm Combo strip (28 positions per strip, PH-NELEDKT_CMBO) from the 400 mm Starter Kit strip (30, PH-DRGB_SKT). The M5 (PH-NELEDKT_M5) has 38 positions. Phanteks lists both 500 mm and 21.7 inches, while OpenRGB lists 550 mm, so the profile identifies this strip by SKU. The 1000 mm M1 (PH-NELEDKT_M1) has 70 positions. Existing saved IDs `phanteks-neon-m4-400mm`, `phanteks-neon-m5-550mm` and `phanteks-neon-m1-1000mm` still resolve to the same counts.

## NZXT

| Component | Positions per unit | Evidence |
| --- | ---: | --- |
| Original F120 RGB or F140 RGB, 26 mm thick, ring-lit | 18 | [F-Series comparison](https://support.nzxt.com/hc/en-us/articles/5238538165787-NZXT-F-Series-RGB-Fan-RGB-RGB-Core-and-RGB-Duo-FAQ) lists both frame thickness and count. |
| F120 or F140 RGB Duo | 20 | [F-Series comparison](https://support.nzxt.com/hc/en-us/articles/5238538165787-NZXT-F-Series-RGB-Fan-RGB-RGB-Core-and-RGB-Duo-FAQ) gives the total for both faces together. |
| F120 or F140 RGB Core | 8 | [F-Series comparison](https://support.nzxt.com/hc/en-us/articles/5238538165787-NZXT-F-Series-RGB-Fan-RGB-RGB-Core-and-RGB-Duo-FAQ) distinguishes the hub-lit Core. |
| Aer RGB 2, 120 or 140 mm | 8 | [120 mm specification](https://support.nzxt.com/hc/en-us/articles/38274797965723-Aer-2-RGB-120-mm-Fan-Specs), [140 mm specification](https://support.nzxt.com/hc/en-us/articles/38136962439835-Aer-2-RGB-140-mm-Fan-Specs) and [port allocation](https://support.nzxt.com/hc/en-us/articles/1260803448530-Aer-RGB-2-Series-FAQs). The specification sheets use the alternate name “Aer 2 RGB”. |
| F120U or F140U Ultra RGB | 32 | [Individual control across the hub and track](https://nzxt.com/blogs/news/nzxt-ultra-rgb-fans-more-light-more-control) and [Ultra model numbers](https://support.nzxt.com/hc/en-us/articles/50945327147163). Both zones share this total. |
| HUE 2 RGB LED strip, 200 / 250 / 300 mm | 6 / 8 / 10 | [RGB connection guide](https://support.nzxt.com/hc/en-us/articles/1260806488769-NZXT-RGB-Connection-Guide), per strip. |
| RGB Underglow, 200 / 300 mm | 10 / 15 | [Underglow kit allocation](https://support.nzxt.com/hc/en-us/articles/1260803395829-NZXT-RGB-Underglow-FAQ), per module. Each kit contains two modules. |

The [pinned NZXT channel table](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/NZXTHue2Controller/NZXTHue2Controller.cpp#L179-L257) independently agrees with the original F-Series, Duo, Core, Aer RGB 2, HUE 2 strip and Underglow counts. The Ultra counts come from NZXT directly.

Two exclusions matter when looking up similar names.

- The 2026 hub-lit [F120 RGB](https://nzxt.com/products/f120-rgb) and [F140 RGB](https://nzxt.com/products/f140-rgb) pages specify eight addressable LEDs. The [2026 support sheet](https://support.nzxt.com/hc/en-us/articles/50750293054491-RGB-Fans-2026-Specs) lists nine LEDs for those same RF-R212S and RF-R214S models. Until the address map is clear, keep these variants out of the catalog and avoid generic F120 RGB or F140 RGB aliases.
- NZXT’s [connection guide](https://support.nzxt.com/hc/en-us/articles/1260806488769-NZXT-RGB-Connection-Guide) lists 18 LEDs per RGB Cable Combs kit. The pinned table allocates 14 for the cable-comb accessory. The scope of the discrepancy is unresolved.

## Corsair

| Component | Positions per unit | Evidence |
| --- | ---: | --- |
| ML120 PRO RGB or ML140 PRO RGB | 4 | [ML PRO RGB launch specifications](https://www.corsair.com/newsroom/press-release/corsair-launches-new-range-of-magnetic-levitation-ml-pro-rgb-fans) cover both fan sizes. |
| SP120 RGB PRO or SP140 RGB PRO | 8 | [SP120 RGB PRO](https://www.corsair.com/newsroom/press-release/corsair-launches-corsair-220t-rgb-airflow-smart-case-and-icue-sp-rgb-pro-fans) and [SP140 RGB PRO](https://www.corsair.com/us/en/p/case-fans/co-9050095-ww/icue-sp140-rgb-pro-performance-140mm-fan-co-9050095-ww). |
| AF120 RGB ELITE or AF140 RGB ELITE | 8 | [AF120 RGB ELITE](https://www.corsair.com/us/en/p/case-fans/co-9050153-ww/icue-af120-rgb-elite-120mm-pwm-fan-co-9050153-ww) and [AF140 RGB ELITE](https://www.corsair.com/us/en/p/case-fans/co-9050155-ww/icue-af140-rgb-elite-140mm-pwm-fan-co-9050155-ww). |
| iCUE LINK QX120 RGB or QX140 RGB | 34 | [QX and LX comparison](https://www.corsair.com/us/en/explorer/diy-builder/fans/lx-vs-qx-fans-whats-the-difference/) reports individual positions across the whole fan. |
| iCUE LINK LX120 RGB or LX140 RGB | 18 | [QX and LX comparison](https://www.corsair.com/us/en/explorer/diy-builder/fans/lx-vs-qx-fans-whats-the-difference/). |
| iCUE LINK LX120-R RGB or LX140-R RGB | 18 | [LX-R reverse fans](https://www.corsair.com/us/en/explorer/diy-builder/fans/icue-link-lx-r-rgb-fans-everything-you-need-to-know/), total across inner and outer loops. |
| iCUE LINK RX120 RGB or RX140 RGB | 8 | [RX comparison](https://www.corsair.com/us/en/explorer/diy-builder/fans/corsair-icue-link-rx-vs-qx-fans-whats-the-difference/) separates the RGB and unlit versions. |
| iCUE LINK RX120 MAX RGB or RX140 MAX RGB | 8 | [RX MAX RGB specifications](https://www.corsair.com/us/en/explorer/diy-builder/fans/corsair-icue-link-rx-max-rx-max-rgb-fans-everything-you-need-to-know/), RGB versions only. |
| RS120 II ARGB or RS140 II ARGB | 8 | [RS II comparison](https://www.corsair.com/us/en/explorer/diy-builder/fans/corsair-rs-ii-and-rs-ii-argb-fans-everything-you-need-to-know/), single fans only. |
| iCUE LS100, 250 / 450 mm | 15 / 27 | [LS100 kit breakdown](https://www.corsair.com/newsroom/press-release/corsair-debuts-new-immersive-desktop-ambient-lighting-system-with-icue-ls100-smart-lighting-strips). Two of each length account for all 84 positions in the starter kit. |
| RGB LED Lighting PRO strip | 10 | [CL-8930002 expansion kit](https://www.corsair.com/ww/en/p/ambient-lights/cl-8930002/corsair-rgb-led-lighting-pro-expansion-kit-cl-8930002), one of four strips. |

The [pinned iCUE LINK table](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/CorsairICueLinkController/CorsairICueLinkProtocol.h#L45-L51) confirms QX, LX, RX RGB and RX MAX RGB counts by family. Its plain RX and RX MAX rows have zero lighting positions. The LX-R count relies on the separate manufacturer description.

## Cooler Master

Open **Tech specifications → Discover** on each product page to see the product number and LED quantity. The fan specifications identify the Addressable Gen 2 RGB profile. The strip overview identifies the same technology. Cooler Master documents individual color control in the [Gen 2 controller guide](https://files.coolermaster.com/landing/addressable-gen-2-rgb-led-controller/block1/html/index.html) and [Controller A1 description](https://legacy.coolermaster.com/en-global/products/led-controller-a1/). Select the exact model and product number. The original Halo and Halo² are separate generations.

| Component | Product number | Positions per unit |
| --- | --- | ---: |
| [MasterFan MF120 Halo²](https://legacy.coolermaster.com/en-global/products/masterfan-mf120-halo2/) | MFL-B2DN-21NP2-R2 | 24 |
| [MasterFan MF140 Halo²](https://legacy.coolermaster.com/en-global/products/masterfan-mf140-halo2/) | MFL-B4DN-16NP2-R2 | 24 |
| [Mobius 120P ARGB](https://legacy.coolermaster.com/en-global/products/mobius-120p-argb/) | MFZ-M2DN-24NP2-R1 | 8 |
| [Mobius 140P ARGB](https://legacy.coolermaster.com/en-global/products/mobius-140p-argb/) | MFZ-M4DN-19NP2-R1 | 8 |
| [SickleFlow 200 ARGB](https://legacy.coolermaster.com/en-global/products/sickleflow-200-argb/) | MFX-B3DN-08NP2-R1 | 12 |
| [Addressable RGB LED Strip, 400 mm](https://legacy.coolermaster.com/en-global/products/addressable-rgb-led-strip/) | MFX-GSHN-40NNN-R1 | 30 |

## ARCTIC, be quiet! and Fractal Design

| Component | Positions per unit | Evidence |
| --- | ---: | --- |
| ARCTIC P14 PWM PST A-RGB | 12 | [ACFAN00239A](https://www.arctic.de/en/P14-PWM-PST-A-RGB/ACFAN00239A) describes independent control in the fan hub. |
| be quiet! Light Wings 140mm PWM Reverse | 20 | [Reverse series announcement](https://www.bequiet.com/en-us/apps/press/17657-be-quiet-expands-light-wings-series-with-reverse-flow-models) explicitly counts individually addressable positions on this model. The LX version has a different design. |
| Fractal Design Aspect 12 RGB or 14 RGB, standard and PWM | 6 | [Aspect lighting description](https://www.fractal-design.com/news/fractal-launches-aspect-fans/) and [Adjust Pro setup counts](https://support.fractal-design.com/support/solutions/articles/4000226390-using-argb1-devices-on-the-adjust-pro-hub-and-web-app). |
| Fractal Design Prisma AL-12 or AL-14, standard and PWM | 6 | [Prisma AL specification](https://assets.fractal-design.com/files/uxzbxy2o/production/226625c4f0ae09ac294eb8d3cd172f7b9a137904.pdf) and [Adjust Pro setup counts](https://support.fractal-design.com/support/solutions/articles/4000226390-using-argb1-devices-on-the-adjust-pro-hub-and-web-app). |
| Fractal Design Prisma AL-18 ARGB PWM | 12 | [Adjust Pro setup example](https://support.fractal-design.com/support/solutions/articles/4000226390-using-argb1-devices-on-the-adjust-pro-hub-and-web-app) allocates 24 positions for a pair of 180 mm fans. |

No count transfers to a differently named Pro, LX, reverse-flow, single-frame or unlit revision. When adding a variant, follow the [hardware catalog contribution guide](HARDWARE_CATALOG.md) and check the per-unit figure against the source before updating the release snapshot.
