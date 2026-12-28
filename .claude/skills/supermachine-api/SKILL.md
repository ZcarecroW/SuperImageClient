---
name: supermachine-api
description: Complete reference for the supermachine.art REST API (dev.supermachine.art/v1) as it really behaves, verified live on 2026-12-01 - every endpoint with request and response shapes, rate limits, errors, credits and gems, pricing, the undocumented dryRun and style fields, per-model image limits, samplers, what does not work (ControlNet, dryRun on tools), the gallery listing quirks, video and premium (GEM) model schemas, and the Supermachine MCP server. Use whenever you write or change code that talks to Supermachine (crates/api, the runner, cost or planning code), map its JSON to Rust types, compute costs, add an API feature, or debug an API error.
---

# Supermachine API (verified live 2026-12-01)

Sources: the official docs at https://devs.supermachine.art (a JS-rendered SPA: read it in a
browser; all 27 pages were read on 2026-12-01 and again on 2026-12-28: unchanged), the knowledge base https://docs.supermachine.art
(about the web app; partly outdated for the API), the public web-app bundle (sampler list), and
live calls with a test key. Anything marked **observed** was seen on the wire and is not in the
docs. `references/catalog.md` has the model families, the premium/video schemas and the per-model
image limits; read it when you touch models, pricing or the Create form.

Access needs the Master plan or a Lifetime Deal 3X+ (other plans get 403). **Never commit, log or
print a real key.** Keys look like `sk-` + 32 lowercase alphanumerics.

## Basics

| | |
|---|---|
| Base URL | `https://dev.supermachine.art/v1` |
| Auth | `Authorization: Bearer sk-…` on every request (also the reads) |
| Bodies | JSON; images are **base64** strings, raw or `data:image/png;base64,`-prefixed, no newlines |
| Async | Generation and all tools except image-to-prompt return a `batchId`; poll `GET /images?batchId=` (or `/videos?batchId=`) |
| Ids | **Strings** (`"pw77ym1w11a78vp"`), although the docs show numbers. Old gallery items carry `batchId: 0` (a number). Accept both |
| Downloads | Result `url`s (riku-assets.com, vm.runware.ai for videos) need no auth |

## Endpoints (complete list)

| Method | Path | Budget | Purpose |
|---|---|---|---|
| GET | `/user` | read | account, balances; validates a key |
| GET | `/models?type=image\|video&categoryId=&page=&perPage=` | read | models (see quirks) |
| GET | `/models/categories` | read | model categories |
| GET | `/models/gems?page=&perPage=` | read | premium (GEM) image models, fields in `inputs` |
| GET | `/models/gems/:slug`, `/models/gems/id/:id` | read | one GEM model |
| GET | `/loras?modelId=&categoryId=&page=` | read | LoRA styles of a model (**modelId required**, 400 without) |
| GET | `/loras/categories` | read | LoRA categories |
| GET | `/characters?modelId=&categoryId=&page=` | read | consistent characters (**modelId required**) |
| GET | `/characters/categories` | read | character categories |
| POST | `/generate` | write | classic (credit) image generation |
| POST | `/generate/gem` | write | premium image or video generation (gems) |
| GET | `/images?batchId=&folderId=&page=&perPage=` | read | poll / browse images |
| GET | `/images/:id` | read | one image |
| POST | `/images/:id/move` `{folderId}` | write | move (0 = uncategorised) |
| DELETE | `/images/:id` | write | delete permanently |
| GET | `/videos?batchId=&page=` | read | poll / browse videos |
| GET | `/videos/:id` | read | one video |
| DELETE | `/videos/:id` | write | delete permanently |
| GET | `/folders?page=&perPage=&sortBy=name\|createdAt&orderBy=asc\|desc` | read | folders |
| GET | `/folders/:id` | read | one folder |
| POST | `/folders` `{name}` | write | create |
| PUT | `/folders/:id` `{name}` | write | rename |
| DELETE | `/folders/:id[?deleteImages=true]` | write | delete (images move to uncategorised unless `deleteImages`) |
| POST | `/tools/image-to-prompt` `{image}` | write | 0.4 credits, **sync** |
| POST | `/tools/remove-background` `{image, folderId?}` | write | 2 credits, async |
| POST | `/tools/faceswap` `{faceImage, targetImage, folderId?}` | write | 2 credits, async |
| POST | `/tools/upscale` `{image, upscaler?, factor?, faceEnhance?, folderId?}` | write | 2 credits, async |
| POST | `/tools/instruct` `{image, instruction, folderId?}` | write | 2 credits, async |
| POST | `/tools/flux-img2img` `{image, prompt?, autoPrompt?, denoise?, folderId?}` | write | 2 credits, async |
| POST | `/auth/token-exchange`, `/auth/regenerate-key`, `/auth/revoke-key {apiKey}` | exempt | **web-app session token** (Xano), not an API key: a desktop client cannot call them; send users to supermachine.art → Profile → API to rotate a key |

There are no webhooks in v1 (an old knowledge-base article mentions them; a desktop app could
not receive them anyway). No search, no tags, no favourites, no per-image metadata edits.

## Rate limits

Two budgets per key, **fixed 60 s windows that reset on the minute** (not rolling):

| Budget | Limit | Counts |
|---|---|---|
| Writes | 10 / min | every POST/PUT/DELETE: generate (also `dryRun` and refused 400s), tools, folder changes, moves, deletes |
| Reads | 60 / min | every GET: polling, listings, lookups |

Headers on normal responses: `X-RateLimit-Limit` (10 or 60: tells which budget), `-Remaining`,
`-Reset` (unix seconds); `Retry-After` (seconds) on 429. **Observed:** 400 validation answers
carry no rate headers but still use up the write budget. 429 body:
`{"error":{"code":"RATE_LIMITED","message":"Rate limit exceeded. Please wait before making more requests.","retryAfter":45}}`.
A client tracks both budgets from the headers, queues writes, polls images every 2-3 s and videos
every 10-15 s, and caches models, LoRAs and characters (they rarely change).

## Errors

`{"error":{"code":"…","message":"…", …extra}}`

| code | HTTP | notes |
|---|---|---|
| UNAUTHORIZED | 401 | missing, invalid or revoked key |
| FORBIDDEN | 403 | plan without API access |
| NOT_FOUND | 404 | image, folder, model … |
| VALIDATION_ERROR | 400 | `"prompt is required"`, `"Invalid image format. Provide a base64 encoded image."`, `"no matching generation method"` (ControlNet, see below), `"Vega renders at most 2 images per request"` (per-model limit, see below) |
| INVALID_RESOLUTION | 400 | extra `availableResolutions: ["512x512 (Square (512x512))", …]` |
| INSUFFICIENT_CREDITS | 402 | `"Not enough credits. Required: 4, Available: 2.5"` / `"Not enough gems"` |
| RATE_LIMITED | 429 | extra `retryAfter` |
| INTERNAL_ERROR | 500 | retry with backoff, **but never re-send a POST after a 5xx**: it may have been charged |

## Account

`GET /user` → `{"id":"…","email":"…","name":"…","plan":"Lifetime Deal 5X","credits":4929,"gems":0,"totalCredits":4929}`.
`credits` may be fractional; `totalCredits` is documented as "total credits ever received" but
**observed** equal to `credits`. Plans: free, pro, master, "Lifetime Deal NX" … Credits pay for
classic models and tools; gems for premium image models and all video models.

## Models

`GET /models` without `type` (or with any unknown type, **observed**: `controlnet`, `diy`,
`gems` all fall back) lists classic (`type: "diy"`, 80) and premium image models
(`type: "image"`, 35) = 115. `type=video` lists the 18 video models. **Pagination caps at 20 per
page** even when `perPage=100` is sent (the response echoes 100, `totalPages` is computed with
20): page until `page >= totalPages`. `/models/gems` and `/folders` honour `perPage=100`.

```json
{
  "id": "pw77ym1w11a78vp", "slug": "supermachine-general", "title": "Supermachine General",
  "description": "…", "type": "diy", "featuredImage": "https://riku-assets.com/generations/…",
  "categories": [{"id": "xyg5n89qf7w5t9c", "name": "Universal"}],
  "usesGems": false, "gemPrice": null,
  "capabilities": {"img2img": true, "lora": true, "character": true, "controlnet": true},
  "config": {
    "guidance": {"default": 7, "min": 5, "max": 12, "step": 1},
    "steps": {"default": 20, "min": 20, "max": 80, "step": 5},
    "resolutions": [{"id": "9f2st5yxbktkbjm", "name": "Square (512x512)", "width": 512, "height": 512,
                     "aspectRatio": "Square", "isXL": false, "creditCost": 1}]
  },
  "inputSchema": { "inputs": [ … ], "baseCost": 560, "minCost": 560, "maxCost": 4032 }   // premium + video only
}
```

- Classic price per image = the chosen resolution's `creditCost` (1 - 2.8). `count` multiplies.
  Models with an empty `resolutions` list (e.g. "Truality Engine") cannot be priced locally: use
  `dryRun`.
- `featuredImage` URLs may carry tracking query strings; they are plain images.
- `GET /models/categories` → 16 `{id, name}`; names repeat (two "Uncensored").
- Model ids are hashids; `/generate` takes the **title**, `/generate/gem` the **id**, LoRA and
  character listings the **id**, and gallery items name the model by **slug** (new items) or
  **title** (old items).

### Per-model limits the API does not publish

- **Images per request.** `count` is 1-4 in the docs, but some models allow fewer and refuse more
  with `VALIDATION_ERROR "<Name> renders at most N images per request"` (observed for Vega: 2).
  The current table is in `references/catalog.md`. A client should split a larger request into
  several (and learn new limits from the message, which names N).
- **Sampler.** The web app hides the sampler for models whose (non-API) config says
  `support_sampler: false`; the API accepts any sampler string without validation (dryRun of
  `"Bogus Sampler"` passes), so a wrong name is silently ignored or defaulted.

## Generate (classic, credits): `POST /generate`

| field | type | notes |
|---|---|---|
| model | string | **model title**, required |
| prompt | string | required |
| negativePrompt | string | |
| width, height | number | must be one of the model's resolutions, else INVALID_RESOLUTION |
| steps | number | default 20; model's range |
| guidance | number | CFG, default 7; model's range |
| sampler | string | default `"Restart"`. The web app offers exactly: Euler a, Euler, LMS, Heun, DPM2, DPM2 a, DPM++ 2S a, DPM++ 2M, LMS Karras, DPM2 Karras, DPM2 a Karras, DPM++ 2M Karras, DPM++ 2S a Karras, Restart |
| seed | number | omit/null = random |
| count | number | 1-4, lower per model (above) |
| folderId | string/number | destination folder; 0 = uncategorised |
| previousBatchId | string/number | "link to previous batch for chaining". **Observed: the new pictures join that batch** — the POST answers with the *previous* batch id, and `GET /images?batchId=` then lists the old and the new pictures together. List the batch before sending and leave those ids out when polling, or results are imported twice. No effect on price |
| img2img | `{image, strength 0..1}` | needs capability `img2img`; dryRun method becomes `Vanilla/img2img`. **Observed:** dryRun also accepts an https URL as `image` |
| controlnet | `{image, moduleId, type}` | **does not work via the API**, see below |
| options | `{tiling, faceEnhance, promptEnhance}` | booleans; accepted |
| style | string | LoRA slug (**undocumented**, see LoRAs) |
| dryRun | bool | price only (**undocumented**, see below) |

→ `{"batchId":"al8oqgd1iit6jdr","method":"Vanilla/text2img","type":"GENERATE","creditsRemaining":4993}`.
A 512×512 job finishes in ~8 s.

### dryRun (undocumented)

`"dryRun": true` on `POST /generate` validates and prices without spending:
`{"dryRun":true,"resolved":{"eachCost":1.5,"model":"supermachine-general.safetensors","width":1024,"height":1024,"method":"Vanilla/text2img","type":"GENERATE","style":{…}}}`
(`style` only with a LoRA). It **uses the write budget**. It does not validate the sampler.
On `/generate/gem` with too few gems it answers `402 "Not enough gems"` instead of a price.
**Tools ignore `dryRun`: the job runs and is charged** (observed: remove-background with
`dryRun: true` cost 2 credits and produced an image). Price tools from the fixed table.

### ControlNet: documented, not usable

Every documented combination answers `400 VALIDATION_ERROR "no matching generation method"`
(observed for types canny, openpose, depth, composition, superclone, `reference_only`, `Canny`,
with `moduleId` 0, 1, 2, 7, a model hashid, and none; on Supermachine General, Absolute Reality,
Dreamshaper, Supermachine Pro; with and without img2img). The web app sends
`controlType: "reference_only"` with the id of an internal ControlNet model that the public API
does not list. Do not offer ControlNet in a client until the API documents its module ids;
keep the request type so it can be switched on.

## LoRA styles and characters

`GET /loras?modelId=…&categoryId=&page=` → items
`{id, name, slug, triggerWords:[…], featuredImage, strength:{default,min,max}, hasNegativePrompt}`,
20 per page (e.g. 25 Nova styles). `GET /loras/categories` → Environment, Web Assets, Slider
Effects, Nova Styles, Nova Enhancers, Nova Unrestricted. Items carry no category: to group them,
list once per `categoryId`.

Applying one: the docs only say "put the trigger words in the prompt". **Observed:**
`"style": "<slug>"` on `/generate` applies the LoRA (dryRun echoes
`"style":{"loraId":"nova-retroanime","slug":"nova-retroanime","strength":1}`); unknown fields
(`loras`, `lora`) are ignored. Do both: send `style` and add the trigger words. `strength`
objects can be degenerate (`{"default":1,"min":0,"max":0}`): clamp sensibly.

`GET /characters?modelId=…&categoryId=&page=` → items
`{id, slug, name, description, embedCode, featuredImage, compatibleModelId}`, 20 per page.
Put `embedCode` in the prompt and use the compatible model. `GET /characters/categories` →
Female, Male, Young Adult, Middle Aged.

## Generate premium image / video (gems): `POST /generate/gem`

`{modelId, formValues:{…schema fields…}, folderId?, previousTaskId?}` →
`{"batchId":"…","taskId":"8f0d68d1-…","gemsRemaining":92052}`. Premium images land in
`/images`, videos in `/videos`. `previousTaskId` (string) chains from an earlier gem task;
untested live (no gems), so treat it like `previousBatchId`: the results may join the earlier
batch, list it first.

`inputSchema` = `{"inputs":[Field], "baseCost", "minCost"?, "maxCost"?}`; a Field:
`{name, type, required, displayName, description, default, placeholder?, order, min?, max?, step?, minLength?, maxLength?, options?:[{label, value, gemMultiplier?}], maxFiles?, multiple?, acceptedFormats?, maxFileSize?}`.
Types: `text`, `textarea`, `number`, `slider`, `boolean`, `dropdown`, `multi_select`,
`dropzone` (base64 image, or a list when `multiple`/`maxFiles > 1`). Option `value` may be a
string or a number. `GET /models/gems` puts the fields in `inputs` instead of `inputSchema`.

Price = `baseCost` (or `gemPrice`) × the chosen options' `gemMultiplier`s × `numberResults`.
Several models report `gemPrice: 0` / `baseCost: 0` with a `minCost`/`maxCost` range (GPT Image
2, Seedream 3.0, most new video models): show the range, the exact price is only known after
sending (dryRun answers 402 without gems). GEM image models cost ~10-285 gems, videos
~100-66,000. Jobs can take minutes; they fail terminally within ~75 min worst case (refunded).

## Polling and the gallery

`GET /images?batchId=&folderId=&page=&perPage=` →
`{items:[Image], pagination:{page, perPage, totalItems, totalPages}}`

```json
{"id":"lbtqzujik7iwt8h","batchId":"al8oqgd1iit6jdr","url":"https://riku-assets.com/generations/….png",
 "status":"completed","error":null,"prompt":"…","negativePrompt":"","model":"supermachine-general",
 "width":512,"height":512,"steps":20,"guidance":7,"seed":1583617434,"folderId":null,
 "createdAt":"2026-12-01T00:02:29.348Z"}
```

- `status`: `generating` (url empty) → `completed` (url set) or `failed` (terminal, `error`
  says why, credits refunded). Right after a POST the batch can list **zero items** for a moment:
  that is "pending", not failure.
- **Gallery quirks (observed):** without `folderId` the listing holds only the **10 newest
  images that are in no folder** (`totalItems: 10`, older unfoldered images are not listed);
  `folderId=0` lists **nothing** (items carry `folderId: null`, not 0). The only way to browse
  everything is folder by folder.
- Old items (made in the web app) have `batchId: 0`, `createdAt: ""`, and `model` = the title.
- Tool results have `model: ""`, `width: 0`, `height: 0`, and `prompt` = the tool's input
  (the upscaler name, the instruction).
- `perPage=100` is honoured here.

`GET /videos?batchId=&page=` → items `{id, batchId, url, thumbnail, status, error, prompt, model (title), createdAt}`;
pagination `{page, perPage, totalItems, hasMore}` (no `totalPages`; `perPage: 0` when empty).

Single items: `GET /images/:id`, `GET /videos/:id`. Move: `POST /images/:id/move {folderId}` →
`{"success":true,"imageId":…,"folderId":…,"message":"Image moved to folder …"}`. Delete:
`{"success":true}` (permanent). Suggested polling timeouts: 5 min images, 15 min videos.

## Folders

List items `{id, name, imageCount, coverUrl, createdAt}` (`coverUrl` null when empty). Create →
the folder object; rename → `{id, name, message}`; delete → `{success, message}`.

## Tools

All take base64 (`data:` prefix optional); results appear in `/images` (`folderId` files them).
Async ones answer `{"batchId":…, "tool":"upscale", "creditsCost":2, "creditsRemaining":…}`.

| endpoint | parameters | defaults |
|---|---|---|
| image-to-prompt | `image` | sync → `{prompt, creditsCost: 0.4, creditsRemaining}` |
| remove-background | `image` | transparent PNG |
| faceswap | `faceImage` (the face), `targetImage` (the picture) | |
| upscale | `upscaler`: `"R-ESRGAN 4x+"` \| `"R-ESRGAN 4x+ Anime6B"`; `factor` 1.5-4 step 0.5; `faceEnhance` | 4x+, 1.5, false |
| instruct | `instruction` ("make it sunset") | |
| flux-img2img | `prompt` (required when `autoPrompt` false), `autoPrompt`, `denoise` 0-1 | true, 0.8 |

## The Supermachine MCP server (for chat agents, not for this app)

`https://mcp.supermachine.art/mcp` (Streamable HTTP, OAuth 2.1 with dynamic client registration
and PKCE, no API key; same plan rule). 25 tools: get_account, list_models (image | gems | video),
get_model, estimate_cost (server dry run), generate_image, generate_gem, generate_video,
wait_for_batch, list_images, get_image, delete_image, move_image, list_videos, get_video,
delete_video, list_folders, create_folder, rename_folder, delete_folder, image_to_prompt,
remove_background, upscale, faceswap, instruct, flux_img2img. Paid tools take `max_cost` and
refuse with the quoted price when over it; tool image arguments may be URLs. Same 10/60 per
minute budgets. Claude Code: `claude mcp add --transport http supermachine https://mcp.supermachine.art/mcp`.
(SuperImage Studio ships its own MCP server, `superimage-cli mcp`, which works on the local
library and the running app; see docs/automation.md.)

## Testing without spending

- `GET` endpoints are free. `dryRun` on `/generate` is free but uses the write budget.
- Tools have **no** free dry run (see above).
- The cheapest real job: a classic SD1.5 model at 512×512, count 1 = 1 credit.
- Gem and video endpoints cannot be exercised with a 0-gem account beyond the 402 answer.
- The test key for live tests is read from the file named by `SUPERIMAGE_LIVE_KEY_FILE`.
