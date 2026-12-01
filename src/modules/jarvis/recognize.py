"""Record one command from ALSA and transcribe it entirely in memory."""

import json
import os
import subprocess
import sys

SAMPLE_RATE = 16000


def main():
    model_path = sys.argv[1]
    if not os.path.isdir(model_path):
        sys.exit("Jarvis: Install the Jarvis speech model to enable voice commands.")
    try:
        from vosk import KaldiRecognizer, Model, SetLogLevel
    except ImportError:
        sys.exit("Jarvis: Install Vosk in the Jarvis Python environment.")

    device = os.environ.get("DECK_JARVIS_CAPTURE", "default")
    try:
        recording = subprocess.Popen(
            ["arecord", "-q", "-D", device, "-r", str(SAMPLE_RATE),
             "-c", "1", "-f", "S16_LE", "-t", "raw", "-d", "5"],
            stdout=subprocess.PIPE,
        )
    except FileNotFoundError:
        sys.exit("Jarvis: Install alsa-utils to record voice commands.")
    print("listening", flush=True)
    pcm, _ = recording.communicate()
    if recording.returncode:
        sys.exit("Jarvis: Could not record. Check the microphone and ALSA access.")
    print("recognizing", flush=True)

    SetLogLevel(-1)
    recognizer = KaldiRecognizer(Model(model_path), SAMPLE_RATE)
    segments = []
    for start in range(0, len(pcm), 8000):
        if recognizer.AcceptWaveform(pcm[start:start + 8000]):
            segments.append(json.loads(recognizer.Result())["text"])
    segments.append(json.loads(recognizer.FinalResult())["text"])
    print(" ".join(filter(None, segments)), flush=True)


if __name__ == "__main__":
    main()
