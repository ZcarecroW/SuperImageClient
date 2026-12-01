# Supermachine catalog facts (verified 2026-12-01)

What the model listings do not say, measured with `dryRun` against every classic model and read
from the premium and video schemas. Models come and go: treat this as the state of that day and
let the client learn from error messages (see SKILL.md).

## Classic (credit) models: 80

- Every listed classic model was priced by `dryRun` with `count: 4` at its cheapest resolution.
  **All server prices matched `resolution.creditCost`** (1 for 512×512 SD1.5, 1.3 for 768×1024
  Flux family, 1.6 for 768×768 SDXL). "Truality Engine" has no `resolutions` in the listing and
  priced at 1.5 for 1024×1024.
- **Images per request:** all accept 4 except **Supermachine Vega** and **Supermachine Vega Text**
  (`"Vega renders at most 2 images per request"`).
- **Listed but unusable:** "Waifu Diffusion" (slug `waifu-diffusion`) answers
  `VALIDATION_ERROR "model not found"` on `/generate`. A client should mark such a model as
  unavailable when it sees this answer rather than offering it again.
- `resolved.model` in a dryRun names the checkpoint file (`supermachine-general.safetensors`,
  `flux-sd35zimage`, `krea2` for Nova): useful only for support questions.

Families (by capabilities and config):

| Family | Count | Capabilities | Resolutions | Steps / guidance |
|---|---|---|---|---|
| SD1.5 customs (Supermachine General, Absolute Reality, Dreamshaper …) | 59 | img2img, lora, character, controlnet | 22, 512-768 px, 1-1.3 credits | steps 20-80, guidance 5-12 |
| SDXL customs (AbstractXL, Animagine XL, Crystal Clear XL …) | 8 | img2img | 6, 768-1024 px, 1.6-2.8 credits | steps 20-40 |
| Flux / "Pro" family (Flux, Supermachine One, NextGen, Dream, Lumina 2, Shuttle …) | ~12 | none | 10, from 768×1024 at 1.3 | fixed |
| Supermachine Nova | 1 | lora (LoRA styles via `style`) | Flux sizes | fixed 20 / 7 |

`capabilities.controlnet: true` does not mean ControlNet works through the API (it does not; see
SKILL.md).

## Premium (GEM) image models: 35

Fields seen across all schemas (count of models): positivePrompt (all), dimensions (dropdown,
~all), numberResults (slider or dropdown), outputFormat, seed (number), referenceImages
(dropzone, multiple), seedImage, steps, CFGScale, negativePrompt, promptExtend, quality,
moderation, renderingSpeed, magicPrompt, styleType, characterReferenceImages, strength,
thinkingLevel, enhancePrompt, colors and backgroundColor (text), inputImage, width/height
(dropdowns). Field types in use: dropdown, slider, textarea, dropzone, number, boolean, text.
No model uses `multi_select` today, but the type is documented.

Prices (`gemPrice` = `baseCost`): 10 (P-Image 1.0) to 285 (Nano Banana 2). Unpriced
(`gemPrice: 0`, range only): GPT Image 2 (16-41,760), P-Image Ideogram (6-1,040),
Seedream 3.0 (38-360).

## Video models: 18 (all gems)

Common fields: positivePrompt, frameImages (dropzone: first/last frame), dimensions, duration
(slider or dropdown), numberResults, outputFormat, outputQuality, audio/sound, seed, CFGScale,
fps, cameraFixed, promptUpsampling. Ovi Video Speech takes `inputImage`.

Priced: Hailuo 2.3 (560, max 4,032), Hailuo 2.3 Fast (380), Kling 3.0 Standard (840), Ovi (400),
Sora 2 (800), Sora 2 Pro (2,400), Wan 2.5 (460), Seedance 1.0 Pro (50 base, 250-6,000).
Range only (`gemPrice: 0`): Flux 3 Video (1,875-51,000), Veo 3.1 Lite (400-4,800), Grok Imagine
Video (100-8,500), Kling 3.0 4K (2,520-50,400), Kling 3.0 Pro (672-20,160), P-Video (10-4,800),
Seedance 2.0 (600-49,500), Seedance 2.0 Mini (320-10,800), Seedance 2.5 (1,000-66,000),
Wan 2.7 (440-19,800).

## Categories

- Models (16): Vector, SDXL, Pro, Uncensored (×2), Fast Generation, Original Models, Custom
  Models, Edit Image, Drawing & Illustrations, Face Consistence, Portrait, Digital Art, Anime,
  Photorealistic, Universal.
- LoRAs (6): Environment, Web Assets, Slider Effects, Nova Styles, Nova Enhancers, Nova
  Unrestricted. Nova has 25 styles; strengths like `{default 1, min 0.6, max 1.2}`.
- Characters (4): Female, Male, Young Adult, Middle Aged. Supermachine General has 50.

## HTTP client notes

- Cloudflare sits in front of the API: requests with some default client user agents
  (**Python-urllib** observed) get `403` with the plain-text body `error code: 1010`. Always send a
  descriptive `User-Agent` (the app sends `SuperImageStudio/<version>`).
- `/characters` answered one transient `500` during a burst of reads; the read retry covered it.
