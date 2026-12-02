"""A made-up live speech service for the trial: one word per 300 ms of sound, the last three not final yet.
standin.py PORT MODE   MODE: clean | abort (dies at 7 s without a goodbye) | stall (stops answering at 7 s)"""
import json
import sys

from aiohttp import WSMsgType, web

KEY, MODE = "test-key", sys.argv[2]
state = {"streams": 0}
W = [f"w{i}" for i in range(4000)]


async def ws(req):
    s = web.WebSocketResponse()
    await s.prepare(req)
    if req.headers.get("Authorization") != f"Bearer {KEY}":
        await s.send_json({"tokens": [], "error_code": 401, "error_type": "unauthenticated"})
        await s.close()
        return s
    state["streams"] += 1
    bad = MODE in ("abort", "stall") and state["streams"] == 1
    json.loads((await s.receive()).data)
    got = done = 0

    async def answer(upto, final, **extra):
        nonlocal done
        t = [{"text": " " + W[k], "start_ms": k * 300, "end_ms": k * 300 + 280, "is_final": k < final, "speaker": "1"} for k in range(done, upto)]
        done = max(done, final)
        await s.send_json({"tokens": t, "final_audio_proc_ms": done * 300, "total_audio_proc_ms": upto * 300, **extra})

    async for m in s:
        if m.type == WSMsgType.BINARY:
            got += len(m.data)
            if bad and got / 32000 >= 7:
                if MODE == "abort":
                    req.transport.abort()
                    return s
                continue
            n = int(got / 32000 / .3)
            await answer(n, max(done, n - 3))
        elif m.type == WSMsgType.TEXT and m.data == "":
            if bad and got / 32000 >= 7:
                continue
            n = int(got / 32000 / .3)
            await answer(n, n, finished=True)
            await s.close()
    return s


app = web.Application()
app.router.add_get("/transcribe-websocket", ws)
web.run_app(app, host="127.0.0.1", port=int(sys.argv[1]), print=None)
