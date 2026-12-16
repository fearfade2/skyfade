"""Generate an isolated ALSA config for the synthetic voice QA fixture."""
from hashlib import sha256
from pathlib import Path
import tempfile

fixture = Path(__file__).resolve().with_name("dobroe-utro.s16le")
raw = fixture.read_bytes()
digest = "170412dd26ef2e3411567dc80d0a65160d9cfe4624bd662350002db2bcf5aec9"
if len(raw) != 192_000 or sha256(raw).hexdigest() != digest:
    raise SystemExit("Synthetic fixture missing or changed; do not record.")
dirpath = Path(tempfile.mkdtemp(prefix="skyfade-synthetic-", dir="/tmp"))
(dirpath / "fixture.s16le").write_bytes(raw)
config = dirpath / "asound.conf"
config.write_text(f"""pcm.null {{ type null }}
pcm.!default {{
  type file
  slave.pcm "null"
  file "/dev/null"
  infile "{dirpath}/fixture.s16le"
  format "raw"
}}
""", encoding="ascii")
print(config)
