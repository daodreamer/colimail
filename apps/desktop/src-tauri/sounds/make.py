"""Makes the sounds for new mail, only from calculated waves: nobody else has a right to them.

python make.py    Needs NumPy. Writes the same files again.
"""

import wave
from pathlib import Path
import numpy as np

RATE = 44100
# How loud `Windows Notify System Generic.wav` of Windows 11 is, measured by `loudness`.
LOUDNESS = -27.272820208344264
# Windows plays a file with one channel this much quieter on two speakers.
ONE_CHANNEL = 10 * np.log10(2)
HERE = Path(__file__).parent
rng = np.random.default_rng(7)

def seconds(length): return np.arange(int(RATE * length)) / RATE

def bell(freq, length, partials, attack=0.004):
    """A struck body: each partial is (ratio, strength, seconds until it has faded to 1/e)."""
    t = seconds(length)
    tone = sum(a * np.exp(-t / d) * np.sin(2 * np.pi * freq * r * t) for r, a, d in partials)
    return tone * np.minimum(t / attack, 1)

def band(noise, low, high):
    """Only the frequencies from low to high, with soft edges."""
    f = np.fft.rfftfreq(len(noise), 1 / RATE)
    keep = 1 / (1 + (low / np.maximum(f, 1)) ** 6) / (1 + (f / high) ** 6)
    return np.fft.irfft(np.fft.rfft(noise) * keep, len(noise))

def mix(length, *parts):
    out = np.zeros(int(RATE * length))
    for start, sound in parts:
        i = int(RATE * start); n = min(len(sound), len(out) - i)
        out[i:i + n] += sound[:n]
    return out

def room(dry, amount, decay=0.22):
    t = seconds(0.7)
    tail = band(rng.standard_normal(len(t)), 300, 5000) * np.exp(-t / decay) * np.minimum(t / 0.012, 1)
    tail /= np.sqrt(np.sum(tail ** 2))
    n = len(dry) + len(tail)
    wet = np.fft.irfft(np.fft.rfft(dry, n) * np.fft.rfft(tail, n), n)[:len(dry)]
    return dry + amount * wet

GLASS = [(1, 1, .30), (2, .30, .16), (3.01, .10, .09), (5.2, .04, .04)]
WOOD = [(1, 1, .16), (3.93, .22, .05), (9.2, .05, .02)]
HARP = [(1, 1, .26), (2, .42, .17), (3, .20, .11), (4, .10, .07), (5, .05, .05)]
E5, FS5, A5, B5, D5, G5, CS6 = 659.26, 739.99, 880.0, 987.77, 587.33, 783.99, 1108.73

def wings():
    """Two glass notes upwards, the second one trembles like wings and calms down."""
    second = bell(B5, 1.0, GLASS)
    t = seconds(1.0)
    second *= 1 - .45 * np.exp(-t / .28) * (.5 - .5 * np.cos(2 * np.pi * 26 * t))
    return room(mix(1.25, (0, .8 * bell(E5, .9, GLASS)), (.13, second)), .30)

def bird():
    """Two very short calls of a bird above a soft note."""
    def call(a, b, length):
        t = seconds(length); x = t / length
        freq = a + (b - a) * np.sin(np.pi * x * .62)
        phase = 2 * np.pi * np.cumsum(freq) / RATE
        return (np.sin(phase) + .12 * np.sin(2 * phase)) * np.sin(np.pi * x) ** 2
    return room(mix(1.1, (0, .34 * call(2100, 2950, .075)), (.105, .42 * call(2350, 3300, .095)),
                    (.10, .8 * bell(A5, .9, GLASS, .02))), .34)

def layers():
    """Three plucked notes that lie on each other like the cards of a conversation."""
    return room(mix(1.25, (0, .75 * bell(D5, 1, HARP)), (.075, .8 * bell(FS5, 1, HARP)),
                    (.15, .95 * bell(A5, 1, HARP))), .28)

def paper():
    """A sheet is laid down, then one knock on wood."""
    t = seconds(.16)
    sheet = band(rng.standard_normal(len(t)), 1800, 7000) * np.sin(np.pi * (t / .16) ** .6) ** 2
    sheet /= np.max(np.abs(sheet))
    return room(mix(.85, (0, .20 * sheet), (.115, bell(G5, .6, WOOD)), (.205, .55 * bell(CS6 * 1.0595, .6, WOOD))), .22)

def loudness(x, rate=RATE):
    """The loudest 200 ms in dB, without the lows that small speakers do not play."""
    f = np.fft.rfftfreq(len(x), 1 / rate)
    y = np.fft.irfft(np.fft.rfft(x) / (1 + (250 / np.maximum(f, 1)) ** 4), len(x))
    n = min(int(rate * .2), len(y)); p = np.convolve(y ** 2, np.ones(n) / n, "valid")
    return 10 * np.log10(p.max() + 1e-12)

if __name__ == "__main__":
    for make in (wings, bird, layers, paper):
        x = make()
        n = int(RATE * .12); x[-n:] *= np.linspace(1, 0, n) ** 2
        x *= 10 ** ((LOUDNESS + ONE_CHANNEL - loudness(x)) / 20)
        assert np.max(np.abs(x)) < .89
        with wave.open(str(HERE / f"{make.__name__}.wav"), "wb") as w:
            w.setnchannels(1); w.setsampwidth(2); w.setframerate(RATE)
            w.writeframes((x * 32767).round().astype("<i2").tobytes())
