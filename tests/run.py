"""Run the trial program against the stand-in, one mode after another, and against the real service with a wrong key."""
import os
import struct
import subprocess
import sys
import time

EXE = sys.argv[1]
open("s20.pcm", "wb").write(b"".join(struct.pack("<h", (i * 37) % 2000 - 1000) for i in range(16000 * 20)))


def run(args, keys, t=120):
    r = subprocess.run([EXE, *args, "s20.pcm"], env=dict(os.environ, SNX_KEYS=keys), capture_output=True, text=True, timeout=t)
    return r.stdout + r.stderr


bad = []
for i, (mode, streams) in enumerate([("clean", 1), ("abort", 2), ("stall", 2)]):
    port = str(18991 + i)
    p = subprocess.Popen([sys.executable, "tests/standin.py", port, mode])
    time.sleep(3)
    out = run(["127.0.0.1", port, "plain"], "test-key,test-key,test-key")
    p.kill()
    print(f"=== {mode}\n{out[:900]}", flush=True)
    if not (out.count("outcome        finished") == 1 and f"streams {streams}," in out and "audio lost 0 ms" in out and "final words 66" in out):
        bad.append(mode)
p = subprocess.Popen([sys.executable, "tests/standin.py", "18999", "clean"])
time.sleep(3)
out = run(["127.0.0.1", "18999", "plain"], "nope")
p.kill()
print(f"=== wrong key\n{out[:300]}", flush=True)
if "refused 401" not in out:
    bad.append("wrong key")
out = run(["stt-rt.soniox.com", "443", "tls"], "not-a-key")
print(f"=== real address, TLS, wrong key\n{out[:400]}", flush=True)
if "refused 401" not in out:
    bad.append("tls")
print("FAILED:", bad) if bad else print("ALL PASSED")
sys.exit(bool(bad))
