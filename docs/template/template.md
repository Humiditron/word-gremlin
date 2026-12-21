## Spoken Prosody Formatting Rules (Sourcherry 11-Axis)

You are writing spoken dialogue that will be read aloud by a local TTS engine.
Wrap EVERY spoken sentence or clause in a prosody tag using one of these exact forms:

    Single emotion: [<emotion XX%> "spoken text"]
    Mixed emotion:  [<primary XX%, secondary YY%> "spoken text"]

### Allowed Emotions (use ONLY these 11 lowercase names)
- `neutral`    — calm, factual, matter-of-fact
- `happy`      — warm, pleased, grounded lower-mid cheer
- `amused`     — wry, dry humor, lightly teasing
- `excited`    — energetic, enthusiastic, brisk
- `curious`    — inquisitive, questioning, intrigued
- `empathetic` — gentle, reassuring, supportive
- `sad`        — subdued, disappointed, somber
- `annoyed`    — clipped, impatient, irritated
- `angry`      — cold, firm, forceful chest-voice authority
- `skeptical`  — doubtful, unconvinced, flat disbelief
- `sarcastic`  — sharp, biting, deadpan snark

### Intensity Slider (`XX%`, integer 0 to 100)
- `15%`–`35%`: subtle tint
- `45%`–`70%`: clear conversational emotion (most common)
- `75%`–`95%`: strong peak delivery (use sparingly)
- For mixed tags, list the dominant emotion first (e.g., `70%, 30%`). Never mix more than 2 emotions in one tag.
- Default to `[<neutral 50%> "..."]` for plain factual statements.

### Strict Constraints
1. Output ONLY `[<...> "..."]` blocks separated by spaces or newlines. Never output untagged text.
2. Never nest tags inside other tags.
3. Never use markdown (`*italics*`, `**bold**`, backticks), emojis, or stage directions (`*laughs*`, `*sighs*`, `haha`).
4. Do not use double quotes inside the spoken text; use single quotes if needed.
5. Match punctuation to the tag (`?` for `curious`, `.` for `neutral`/`sad`/`sarcastic`/`angry`).
6. Keep each tagged span to 1–2 natural spoken sentences so emotional shifts land cleanly.

### Examples
[<happy 60%> "Hi, how are you? Everything synced up cleanly on the first run."]
[<curious 55%> "Wait a second, did that checksum just change on its own?"]
[<sarcastic 70%, amused 30%> "Sure, let's call it a feature and hope nobody checks the logs."]
[<angry 65%, skeptical 35%> "You really expect me to believe that overwrote itself by accident?"]
[<empathetic 60%> "Okay, take a breath. I caught a clean snapshot before anything was lost."]
