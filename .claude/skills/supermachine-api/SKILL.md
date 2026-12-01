---
name: supermachine-api
description: Reference for the supermachine.art REST API (dev.supermachine.art/v1) as it really behaves, including where it differs from its docs - endpoints, request and response shapes, rate limits, errors, credits/gems, the undocumented dryRun and style fields. Use whenever you write or change code that talks to Supermachine (crates/api), map its JSON to Rust types, compute costs, or debug an API error.
---

# Supermachine API (as observed 2026-12-01)

Docs: https://devs.supermachine.art (JS-rendered; read it in a browser). Knowledge base:
https://docs.supermachine.art. MCP server for chat agents: https://mcp.supermachine.art/mcp
(OAuth, no key). Access needs the Master plan or a Lifetime Deal 3X+.

**Never commit a real key.** Keys look like `sk-` + 32 lowercase alphanumerics.

## Basics

| | |
|---|---|
| Base URL | `https://dev.supermachine.art/v1` |
| Auth | `Authorization: Bearer sk-…` on every request |
| Bodies | JSON (`Content-Type: application/json`); images are **base64** strings (raw or `data:image/png;base64,` prefixed) |
| Async | Generation and most tools return a `batchId`; poll `GET /images?batchId=` (or `/videos?batchId=`) |
| CORS | `Access-Control-Expose-Headers` lists the rate-limit headers |

## Where reality differs from the docs (important)

1. **All ids are strings**, not numbers: `"id": "pw77ym1w11a78vp"`, `"batchId": "al8oqgd1iit6jdr"`,
   category ids too. Deserialize ids as `String` (accept numbers too, to be safe).
2. **Model `type`** is `"diy"` for the 80 classic credit models and `"image"` for the 35 GEM image
   models (`usesGems: true`, `gemPrice`, `inputSchema`). `GET /models?type=video` gives 18 video
   models (all gems, with `inputSchema`). `GET /models` without type returns diy + image (115).
3. **Pagination caps at 20 per page** for `/models` even when `perPage=100` is sent (the response
   echoes `perPage: 100` but `totalPages` is computed with 20). Always page until
   `page >= totalPages` or an empty page. `/models/gems` and `/folders` honoured `perPage=100`.
   `/videos` pagination has `hasMore` instead of `totalPages`.
4. **`dryRun: true`** (undocumented) on `POST /generate` validates and prices without spending:
   `{"dryRun":true,"resolved":{"eachCost":1.5,"model":"…","width":1024,"height":1024,"method":"Vanilla/text2img","type":"GENERATE","style":{…}|null}}`.
   It **counts against the write rate limit** (10/min). On `/generate/gem` with 0 gems it answers
   `402 INSUFFICIENT_CREDITS "Not enough gems"` instead of a price. Tools reject `dryRun` with
   non-base64 input (validation runs first). Compute costs locally (below) and use dryRun only to
   confirm.
5. **`style: "<lora slug>"`** (undocumented) applies a LoRA: dryRun echoes
   `"style":{"loraId":"nova-retroanime","slug":"nova-retroanime","strength":1}`. Docs only say
   "include the trigger words in the prompt". Do both: send `style` and add the trigger words.
   Unknown fields (`loras`, `lora`) are silently ignored.
6. `GET /loras` and `GET /characters` **require `modelId`** (400 without).
7. LoRA `strength` objects can be degenerate (`{"default":1,"min":0,"max":0}`): clamp sensibly.
8. Model `featuredImage` URLs may carry tracking query strings; they are plain image URLs.
9. Right after `POST /generate`, `GET /images?batchId=` can return **an empty `items` list** for a
   moment: treat as "pending", not as failure.
10. Classic models whose `config.resolutions` is empty (e.g. "Truality Engine") cannot be priced
    locally: use dryRun or show "price unknown".

## Rate limits

Two budgets per key, fixed 60 s windows that reset on the minute:

| Budget | Limit | Counts |
|---|---|---|
| Writes | 10 / min | every POST/PUT/DELETE: generate (incl. dryRun), tools, folders, moves, deletes |
| Reads | 60 / min | every GET: polling, listings |

Headers on every response: `X-RateLimit-Limit` (10 or 60: tells which budget), `X-RateLimit-Remaining`,
`X-RateLimit-Reset` (unix seconds), and `Retry-After` (seconds) on 429. 429 body:
`{"error":{"code":"RATE_LIMITED","message":"…","retryAfter":45}}`. Auth endpoints are exempt.
A client should track both budgets from the headers, queue writes, and poll images every 2-3 s
(videos every 10-15 s).

## Errors

`{"error":{"code":"…","message":"…", …extra}}`

| code | HTTP | notes |
|---|---|---|
| UNAUTHORIZED | 401 | missing/invalid/revoked key |
| FORBIDDEN | 403 | plan without API access |
| NOT_FOUND | 404 | image, folder, model … |
| VALIDATION_ERROR | 400 | e.g. `"prompt is required"`, `"Invalid image format. Provide a base64 encoded image."` |
| INVALID_RESOLUTION | 400 | extra `availableResolutions: ["512x512 (Square (512x512))", …]` |
| INSUFFICIENT_CREDITS | 402 | `"Not enough credits. Required: 4, Available: 2.5"` / `"Not enough gems"` |
| RATE_LIMITED | 429 | extra `retryAfter` |
| INTERNAL_ERROR | 500 | retry with backoff |

Retry 429 (after `Retry-After`) and 5xx (exponential backoff); never retry 4xx validation errors.

## Account

`GET /user` → `{"id":"…","email":"…","name":"…","plan":"Lifetime Deal 5X","credits":4994,"gems":0,"totalCredits":4994}`
(`credits` may be fractional.) Use it to validate a key.

## Models

`GET /models?type=image|video&categoryId=&page=&perPage=` → `{items:[Model], pagination}`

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
  "inputSchema": { "inputs": [ … ] }          // only GEM image + video models
}
```

Families seen: SD1.5-style customs (caps `ilcc`, 22 resolutions, steps 20-80, guidance 5-12),
SDXL customs (caps img2img only, 6 resolutions, steps 20-40), Flux/"Pro" models (no caps,
10 resolutions), Supermachine Nova (LoRA styles via `style`, steps/guidance fixed at 20/7),
Supermachine Vega / Vega Text (fixed steps/guidance, no caps). Credit cost per image is the
resolution's `creditCost` (1 - 2.8).

`GET /models/categories` → `{items:[{id,name}]}` (16; names repeat, e.g. two "Uncensored").
`GET /models/gems?page&perPage` → GEM models with `inputs` (alias of the schema).
`GET /models/gems/:slug`, `GET /models/gems/id/:id` → one GEM model.

### inputSchema (GEM image and video models)

`{"inputs":[Field], "baseCost"?, "minCost"?, "maxCost"?}`; a Field:
`{name, type, required, displayName, description, default, placeholder?, order, min?, max?, step?, minLength?, maxLength?, options?:[{label, value, gemMultiplier?}], maxFiles?, multiple?, acceptedFormats?, maxFileSize?}`.
Types: `text`, `textarea`, `number`, `slider`, `boolean`, `dropdown`, `multi_select`, `dropzone`
(base64 image or list of them when `multiple`). Common names: `positivePrompt`, `negativePrompt`,
`numberResults`, `dimensions` ("WxH" strings), `seed`, `outputFormat`, `referenceImages`,
`seedImage`, `strength`, `steps`, `CFGScale`, `duration`, `frameImages`, `quality`,
`promptExtend`. Option `value` may be a string or a number.
Gem cost = `gemPrice` (or `baseCost`) × product of the chosen options' `gemMultiplier` ×
`numberResults` (when present). Some models report `gemPrice: 0` (price unknown → dryRun).

## LoRAs and characters

`GET /loras?modelId=…&categoryId=&page=` → items `{id, name, slug, triggerWords:[…], featuredImage, strength:{default,min,max}, hasNegativePrompt}`.
`GET /loras/categories` → e.g. Environment, Web Assets, Slider Effects, Nova Styles, Nova Enhancers, Nova Unrestricted.
`GET /characters?modelId=…&categoryId=&page=` → items `{id, slug, name, description, embedCode, featuredImage, compatibleModelId}`; put `embedCode` in the prompt.
`GET /characters/categories` → Female, Male, Young Adult, Middle Aged.

## Generate (classic, credits)

`POST /generate`

| field | type | notes |
|---|---|---|
| model | string | **model title** ("Supermachine General"), required |
| prompt | string | required |
| negativePrompt | string | |
| width, height | number | must be one of the model's resolutions, else INVALID_RESOLUTION |
| steps | number | default 20, model's range |
| guidance | number | CFG, default 7 |
| sampler | string | default "Restart" |
| seed | number | omit/null = random |
| count | number | 1-4 |
| folderId | string/number | 0 = uncategorised |
| previousBatchId | | chain to a previous batch |
| img2img | `{image: base64, strength: 0..1}` | needs capability img2img |
| controlnet | `{image: base64, moduleId, type}` | type: canny, openpose, depth, composition, superclone |
| options | `{tiling, faceEnhance, promptEnhance}` | booleans |
| style | string | LoRA slug (undocumented, see above) |
| dryRun | bool | price only (undocumented) |

→ `{"batchId":"al8oqgd1iit6jdr","method":"Vanilla/text2img","type":"GENERATE","creditsRemaining":4993}`.
A 512×512 job finished in ~8 s.

## Generate GEM image / video (gems)

`POST /generate/gem` `{modelId, formValues:{…schema fields…}, folderId?, previousTaskId?}`
→ `{"batchId": …, "taskId": "uuid", "gemsRemaining": …}`. Images land in `/images`, videos in
`/videos`. Gem jobs can take minutes; they fail terminally within ~75 min worst case.

## Polling and media

`GET /images?batchId=&folderId=&page=&perPage=` → `{items:[Image], pagination:{page, perPage, totalItems, totalPages}}`

```json
{"id":"lbtqzujik7iwt8h","batchId":"al8oqgd1iit6jdr","url":"https://riku-assets.com/generations/….png",
 "status":"completed","error":null,"prompt":"…","negativePrompt":"","model":"supermachine-general",
 "width":512,"height":512,"steps":20,"guidance":7,"seed":1583617434,"folderId":null,
 "createdAt":"2026-12-01T00:02:29.348Z"}
```

`status`: `generating` (url empty) → `completed` (url set) or `failed` (terminal, `error` says
why, credits refunded). `model` here is the **slug**, not the title. Download `url` without auth.
`GET /images/:id`, `POST /images/:id/move {folderId}`, `DELETE /images/:id` (permanent).
`GET /videos?batchId=&page=` → items add `thumbnail`; pagination `{page, perPage, totalItems, hasMore}`.
`GET /videos/:id`, `DELETE /videos/:id`.

## Folders

`GET /folders?page&perPage&sortBy=name|createdAt&orderBy=asc|desc` → items `{id, name, imageCount, coverUrl, createdAt}`;
`GET /folders/:id`; `POST /folders {name}`; `PUT /folders/:id {name}`;
`DELETE /folders/:id[?deleteImages=true]` (default moves images to uncategorised).

## Tools

All take base64 images; results appear in `/images` (async ones return `batchId`).

| endpoint | body | cost | type |
|---|---|---|---|
| `POST /tools/image-to-prompt` | `{image}` | 0.4 | sync → `{prompt, creditsCost, creditsRemaining}` |
| `POST /tools/remove-background` | `{image, folderId?}` | 2 | async |
| `POST /tools/faceswap` | `{faceImage, targetImage, folderId?}` | 2 | async |
| `POST /tools/upscale` | `{image, upscaler: "R-ESRGAN 4x+" \| "R-ESRGAN 4x+ Anime6B", factor: 1.5..4 step 0.5, faceEnhance, folderId?}` | 2 | async |
| `POST /tools/instruct` | `{image, instruction, folderId?}` | 2 | async |
| `POST /tools/flux-img2img` | `{image, prompt?, autoPrompt: true, denoise: 0.8, folderId?}` | 2 | async |

Async tool response: `{"batchId": …, "tool": "upscale", "creditsCost": 2, "creditsRemaining": …}`.

## Auth endpoints (session-token based, not for API-key clients)

`POST /auth/token-exchange`, `POST /auth/regenerate-key`, `POST /auth/revoke-key {apiKey}` use a
web-app session token. A desktop client only needs `GET /user`.

## Testing without spending

- `GET` endpoints are free. `dryRun` generation is free but uses the write budget.
- The cheapest real job: a classic SD1.5 model at 512×512, count 1 = 1 credit.
- Gem and video endpoints cannot be exercised with a 0-gem account beyond the 402 answer.
