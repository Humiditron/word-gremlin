# *Moon Unit* Test Spelling Grammar

### 1. Lexical & Phonetic Misspellings

```text
Building a reliable mechanical keyboard requires far more patience than
most beginners initially anticipate. Before ordering any components, you
should definitly research switch acoustics, plate materials, and
stabilizer tolerances so that your final assembly feels consistent across
every single key. Many first-time builders accidentally purchase
incompatible parts because they overlook the subtle differences between
five-pin and three-pin mounting styles. Once the package arrives, inspect
the printed circuit board carefully for bent sockets or cold solder
joints; a single defective pad can cause intermittent chattering that is
notoriously difficult to diagnose after the case is screwed together.
Lubricating tactile switches is another tedious but rewarding step that
significantly reduces spring ping and scratchyness. Apply only a
microscopic layer of grease to the slider rails, because over-lubrication
will mute the crisp bump and make the keystroke feel sluggish and mushy.
When you seperate the housing using a dedicated opener, keep the tiny
copper leaves away from magnetic tools to avoid permanent deformation. If
an unexpected electrical short occured during testing, disconnect the
cable immediatly and verify the diode orientation with a multimeter.
Proper acoustic dampening also plays a major role in the overall typing
experience. Placing thin silicone sheets beneath the circuit board
absorbs hollow reverberations without comprimising the flexible typing
angle. After mounting the keycaps, spend at least twenty minutes running
a diagnostic matrix check to ensure every switch registers cleanly.
Although the entire process demands careful attention to detail, the
resulting custom instrument will recieve daily appreciation for years to
come.
```

### 2. Real-Word Contextual Disambiguation (Homophones & Confusables)

```text
The municipal planning committee met on Tuesday evening to discuss how
the proposed transit corridor would effect local businesses along the
riverfront. Several shop owners expressed concern that prolonged
construction might deter foot traffic, even though the city engineers
promised to maintain clear pedestrian access throughout the summer. The
lead architect, who had spent months refining the blueprint, tried to
assure residents that the new plaza would compliment the historic brick
facades rather than overshadow them. However, a vocal minority argued
that the council was ignoring a fundamental principal of urban design:
preserving affordable storefronts for independent merchants. During the
public comment period, a local bookstore owner noted that her stationary
and fountain pen section had already lost sales due to confusing detour
signs. She asked the board to consider weather temporary tax relief could
be offered while heavy machinery blocked the main intersection. In
response, the city treasurer explained that their was no discretionary
fund available for direct commercial grants, though low-interest loans
remained an option. A representative from the neighborhood association
then attempted to illicit a firmer commitment regarding evening noise
limits, pointing out that many residents live directly above the retail
strip. Before adjourning, the chairperson reminded everyone that the
final environmental report would be published next Friday, and urged
attendees to submit they're written feedback before the deadline. Despite
the tense atmosphere, most participants agreed that a well-executed
transit hub could eventually bring lasting economic vitality to the
entire district.
```

### 3. Grammar & Syntax

```text
Every autumn, a flock of migrating cranes pass directly over the
marshlands near the northern edge of the county. The local conservation
society, along with several university researchers, have been tracking
the birds for nearly two decades to monitor shifts in seasonal nesting
patterns. Walking quietly along the wooden boardwalk at dawn, the distant
calls of the birds can be heard echoing across the misty water. Because
the wetlands is sensitive to agricultural runoff, volunteers regularly
collect water samples and record temperature readings in a shared digital
ledger. Last year, the team discovered that an unusually dry spring had
drove several breeding pairs farther north than expected. Neither the
lead biologist nor her graduate assistants was prepared for such a rapid
change in the regional population. Each volunteer must calibrate their
own handheld sensor before entering the preserve, otherwise the baseline
measurements become unreliable. The director announced that the annual
funding report, which was drafted by three independent auditors, will be
distribute to donors at the end of the month. Although the grant covers
basic laboratory equipment, it does not provide enough resources for
hiring additional field technicians, therefore the existing staff must
work extended shifts during peak migration weeks. By the time winter
arrives, the researchers will have compile thousands of data points that
helps policymakers protect these fragile habitats. Sustaining long-term
ecological studies require steady community engagement, transparent
reporting, and a willingness to adapt when unexpected environmental
trends emerge.
```

### 4. Technical Prose & Code-vs-Prose Boundary

```text
When refactoring a legacy telemetry service, developers often struggle to
isolate network latency from serialization overhead. In our latest
benchmark, the parse_packet_v2 function inside src/net/decoder.rs
consistently outperformed the older JSON pipeline by nearly forty
percent. However, an intermittent race condition still apears whenever
max_concurrent_streams is configured above sixty-four on Linux hosts
running kernel 6.8. To reproduce the issue locally, invoke the test
harness with --release --nocapture and inspect the structured logs
written to /var/log/telemetry/worker_01.jsonl. Notice that the
TcpListener binds to 127.0.0.1:8080 by default, so make sure no
background daemon is allready occupying that port before starting the
suite. During profiling, we observed that excessive heap allocations
inside BufferPool::acquire triggered frequent cache misses under heavy
load. Replacing the dynamic vector with a fixed-size ring buffer
eliminated the bottleneck, although it required updating the
FrameHeader struct to enforce strict 8-byte alignment. Documentation
for the new binary protocol is stored in docs/RFC_042_wire_format.md,
which outlines every opcode, checksum polynomial, and retry backoff
strategy in detail. If a downstream consumer recieves a malformed
payload, the parser must halt immediately and propagate a typed
DecodeError::InvalidCrc rather than silently falling back to default
values. Before merging the pull request, verify that
cargo clippy --all-targets exits with zero warnings and confirm that
all integration tests pass accross both x86_64 and aarch64 build
environments.
```

### 5. Mixed Stress Test (Rare Valid Vocabulary + Subtle Errors)

```text
The antiquarian bookseller arranged the fragile manuscripts beneath a
glass vitrine, taking care to shield the gilded illuminations from direct
ultraviolet light. Among the most prized acquisitions was a
seventeenth-century treatise on mnemonics, complete with intricate
woodcut diagrams and marginalia written in faded iron-gall ink. Although
some collectors dismissed the volume as a quixotic curiosity, historians
valued it's lucid account of early botanical taxonomy, including detailed
sketches of chrysanthemum and rhododendron specimens. Unfortunately, the
catalog description contained several embarassing oversights that
undermined the auction house's credibility. For instance, the provenance
note claimed that the codex had been preserved in a Venetian monastery
since 1642, yet the watermark on the endpapers clearly belonged to a
paper mill that did not exist until the mid-eighteenth century.
Furthermore, the curator's preface misused the word onomatopoeia to
describe a rhythmic alliteration, a subtle blunder that eagle-eyed
scholars noticed immediately. When the auctioneer opened the bidding, two
rival institutions competed fiercely, driving the final price far beyond
the initial appraisal. Neither bidder seemed deterred by the minor foxing
along the spine, nor by the missing colophon at the rear of the binding.
After the gavel fell, the winning representative quietly signed the
transfer ledger and arranged for climate-controlled transport to insure
the pages remained flat during transit to Zurich. Even in an era of
high-resolution digital archives, the tangible allure of rare printed
artifacts continue to captivate researchers, conservators, and private
enthusiasts alike, proving that physical craftsmanship still holds an
irreplaceable place in modern scholarship.
```

---

### Answer Key's

#### 1. Lexical
- **Expected Flags:**
  - `definitly` -> definitely
  - `scratchyness` -> scratchiness
  - `seperate` -> separate
  - `occured` -> occurred
  - `immediatly` -> immediately
  - `comprimising` -> compromising
  - `recieve` -> receive
- **False-Positive Traps (Must Pass Clean):**
  - `stabilizer`, `acoustics`, `five-pin`, `keycaps`, `multimeter`,
    `reverberations`

#### 2. Contextual
- **Expected Flags:**
  - `effect` -> affect
  - `compliment` -> complement
  - `principal` -> principle
  - `stationary` -> stationery
  - `weather` -> whether
  - `their` -> there
  - `illicit` -> elicit
  - `they're` -> their
- **False-Positive Traps (Must Pass Clean):**
  - `riverfront`, `facades`, `storefronts`, `discretionary`, `adjourning`

#### 3. Grammar
- **Expected Flags:**
  - `flock ... pass` -> passes
  - `society ... have been` -> has been
  - Dangling modifier (`Walking quietly... the distant calls`)
  - `wetlands is` -> are
  - `had drove` -> had driven
  - `assistants was` -> were
  - Comma splice (`preserve, otherwise`)
  - `will be distribute` -> distributed
  - Comma splice (`technicians, therefore`)
  - `will have compile` -> compiled
  - `points that helps` -> help
  - `Sustaining ... require` -> requires
- **False-Positive Traps (Must Pass Clean):**
  - `marshlands`, `boardwalk`, `policymakers`,
    singular `their` (`Each volunteer ... their`)

#### 4. Code/Prose
- **Expected Flags:**
  - `apears` -> appears
  - `allready` -> already
  - `recieves` -> receives
  - `accross` -> across
- **False-Positive Traps (Must Pass Clean):**
  - `parse_packet_v2`, `src/net/decoder.rs`, `max_concurrent_streams`,
    `--release`, `--nocapture`, `/var/log/telemetry/worker_01.jsonl`,
    `TcpListener`, `127.0.0.1:8080`, `BufferPool::acquire`,
    `FrameHeader`, `docs/RFC_042_wire_format.md`,
    `DecodeError::InvalidCrc`, `cargo clippy --all-targets`, `x86_64`,
    `aarch64`

#### 5. Mixed
- **Expected Flags:**
  - `it's` -> its
  - `embarassing` -> embarrassing
  - `insure` -> ensure
  - `allure ... continue` -> continues
- **False-Positive Traps (Must Pass Clean):**
  - `antiquarian`, `vitrine`, `mnemonics`, `marginalia`, `quixotic`,
    `taxonomy`, `chrysanthemum`, `rhododendron`, `provenance`, `codex`,
    `onomatopoeia`, `foxing`, `colophon`
	
---

### Raw Input List (25 Words)

```text
teh
recieve
definately
seperate
occured
neccessary
tommorow
wierd
thier
goverment
enviroment
independant
garantee
tounge
rythm
nauseus
fisical
nolidge
skedule
wendsday
burocracy
comouter
becuz
restaraunt
priviledge

```

### Answer Key

| #   | Jank Input    | Expected Output | Failure Mode                         |
| --- | ---           | ---             | ---                                  |
| 1   | `teh`         | `the`           | Adjacent transposition               |
| 2   | `recieve`     | `receive`       | Vowel transposition (`ie`/`ei`)      |
| 3   | `definately`  | `definitely`    | Vowel substitution                   |
| 4   | `seperate`    | `separate`      | Vowel substitution                   |
| 5   | `occured`     | `occurred`      | Dropped double consonant             |
| 6   | `neccessary`  | `necessary`     | Extra double consonant               |
| 7   | `tommorow`    | `tomorrow`      | Shifted double consonant             |
| 8   | `wierd`       | `weird`         | Vowel transposition (`ie`/`ei`)      |
| 9   | `thier`       | `their`         | Vowel transposition                  |
| 10  | `goverment`   | `government`    | Silent consonant omission            |
| 11  | `enviroment`  | `environment`   | Consonant omission                   |
| 12  | `independant` | `independent`   | Suffix confusion (`-ant`/`-ent`)     |
| 13  | `garantee`    | `guarantee`     | Silent vowel omission                |
| 14  | `tounge`      | `tongue`        | Phonetic transposition               |
| 15  | `rythm`       | `rhythm`        | Silent consonant omission            |
| 16  | `nauseus`     | `nauseous`      | Vowel omission                       |
| 17  | `fisical`     | `physical`      | Phonetic substitution (`ph` → `f`)   |
| 18  | `nolidge`     | `knowledge`     | Heavy phonetic mangling              |
| 19  | `skedule`     | `schedule`      | Phonetic substitution (`sch` → `sk`) |
| 20  | `wendsday`    | `Wednesday`     | Phonetic + transposition + casing    |
| 21  | `burocracy`   | `bureaucracy`   | Heavy phonetic vowel collapse        |
| 22  | `comouter`    | `computer`      | Keyboard adjacency (`o` for `p`)     |
| 23  | `becuz`       | `because`       | Informal phonetic contraction        |
| 24  | `restaraunt`  | `restaurant`    | Vowel cluster mangling               |
| 25  | `priviledge`  | `privilege`     | Phonetic consonant insertion         |

