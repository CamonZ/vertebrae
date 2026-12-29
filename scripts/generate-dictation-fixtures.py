#!/usr/bin/env python3
"""Generates speech on this Mac for the real-model dictation tests.

    scripts/generate-dictation-fixtures.py test-output/dictation-fixtures

Writes 16 kHz mono WAV files and `fixtures.json`, which lists for each file the
words its transcript must have. An empty list means that nothing may be
inserted. Keep the files on this Mac: the license of the macOS voices does not
allow to redistribute them.
"""

import argparse
import json
import random
import struct
import subprocess
import sys
import tempfile
import wave
from pathlib import Path

RATE = 16_000

# The first installed voice of a list speaks.
ENGLISH = ["Samantha", "Daniel", "Karen"]
BRITISH = ["Daniel", "Karen", "Samantha"]
SPANISH = ["Paulina", "Mónica"]
CASTILIAN = ["Mónica", "Paulina"]

# name, voices, words per minute, seconds of silence around it, text, expected words
SPEECH = [
    ("english-slow", ENGLISH, 140, 0,
     "Please run all of the tests before you commit.",
     ["run", "tests", "before", "commit"]),
    ("english-fast", BRITISH, 240, 0,
     "Restart the container and check the server logs.",
     ["restart", "container", "server", "logs"]),
    ("spanish-slow", CASTILIAN, 140, 0,
     "Abre el archivo de configuración y cambia el puerto.",
     ["abre", "archivo", "configuración", "puerto"]),
    ("spanish-fast", SPANISH, 220, 0,
     "Explica por qué falla esta función y corrige el error.",
     ["explica", "falla", "función", "corrige", "error"]),
    ("mixed-commit", SPANISH, 170, 0,
     "Haz un commit y abre un pull request con los cambios.",
     ["haz", "commit", "abre", "pull", "request", "cambios"]),
    ("mixed-docker", SPANISH, 200, 0,
     "Necesito correr los tests en Docker antes del deploy.",
     ["necesito", "correr", "tests", "docker", "antes"]),
    ("technical-terms", ENGLISH, 180, 0,
     "Refactor the TypeScript component and run the database migration.",
     ["refactor", "typescript", "component", "database", "migration"]),
    ("padded-silence", ENGLISH, 180, 3,
     "Rename this variable in every file.",
     ["rename", "variable", "every", "file"]),
]


def installed_voices():
    listing = subprocess.run(["say", "-v", "?"], check=True, capture_output=True, text=True)
    return {line.split("  ")[0].split(" (")[0].strip() for line in listing.stdout.splitlines()}


def speak(voices, rate, text):
    installed = installed_voices()
    voice = next((voice for voice in voices if voice in installed), None)
    if voice is None:
        sys.exit(f"Install one of these voices in System Settings: {', '.join(voices)}")
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder, "speech.wav")
        subprocess.run(
            ["say", "-v", voice, "-r", str(rate), "-o", path,
             "--file-format=WAVE", f"--data-format=LEI16@{RATE}", text],
            check=True,
        )
        with wave.open(str(path)) as audio:
            return audio.readframes(audio.getnframes())


def noise(kind, seconds, level):
    """Seeded, so that every Mac gets the same samples."""
    source = random.Random(kind)
    rumble = 0.0
    samples = []
    for index in range(round(seconds * RATE)):
        white = source.uniform(-level, level)
        rumble = rumble * 0.98 + white * 0.2
        # Keys are pressed for 50 ms, twice a second.
        click = white if index % (RATE // 2) < RATE // 20 else white * 0.02
        samples.append({"hiss": white, "rumble": rumble, "typing": click}[kind])
    return struct.pack(f"<{len(samples)}h", *(round(sample * 32767) for sample in samples))


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("folder", type=Path)
    folder = parser.parse_args().folder
    folder.mkdir(parents=True, exist_ok=True)

    fixtures = []

    def write(name, frames, words):
        with wave.open(str(folder / f"{name}.wav"), "wb") as audio:
            audio.setnchannels(1)
            audio.setsampwidth(2)
            audio.setframerate(RATE)
            audio.writeframes(frames)
        fixtures.append({"file": f"{name}.wav", "words": words})

    spoken = []
    for name, voices, rate, padding, text, words in SPEECH:
        silence = bytes(2 * RATE * padding)
        frames = silence + speak(voices, rate, text) + silence
        spoken.append((frames, words))
        write(name, frames, words)
    # Longer than the model takes at once.
    write("long", bytes(RATE).join(frames for frames, _ in spoken),
          [word for _, words in spoken for word in words])
    write("silence", bytes(2 * RATE * 3), [])
    for kind in ("hiss", "rumble", "typing"):
        write(f"noise-{kind}", noise(kind, 3, 0.05), [])

    manifest = json.dumps(fixtures, ensure_ascii=False, indent=2)
    (folder / "fixtures.json").write_text(manifest + "\n", encoding="utf-8")
    print(f"{len(fixtures)} fixtures in {folder}")


if __name__ == "__main__":
    main()
