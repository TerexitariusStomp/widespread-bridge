"""Artifact-manifest attestation + ATproto transport (spec: widespread-protocol
spec/artifact-manifest-v1.md).

Three tools, thin over the ledger libraries:
  wide_attest           sign an in-toto Statement v1 manifest into a reference-format
                        DSSE envelope (securesystemslib + jcs canonicalization)
  wide_publish_atproto  write the envelope as a fyi.widespread.attestation record —
                        rkey is the payload digest, so republishing is idempotent.
                        ATproto is the timestamp/discovery surface, not the proof —
                        the ed25519 signature is the proof.
  wide_verify_atproto   resolve at:// through the account's own DID→PDS walk and
                        verify the embedded envelope. Public read, no auth.

Composition: securesystemslib (reference DSSE), jcs (RFC 8785), atproto python
client for the authenticated write path. Nothing here reimplements them.
"""
from __future__ import annotations

import base64
import hashlib
import json
import os
from typing import Any, Dict


PTYPE_MANIFEST = "application/vnd.more.artifact-manifest.v1+json"
COLLECTION = "fyi.widespread.attestation"

_B58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"


def _b58encode(raw: bytes) -> str:
    # base58btc encode — the one-component subset of multiformats (MIT);
    # depend on multiformats if the full multicodec table is ever needed.
    num = int.from_bytes(raw, "big")
    out = ""
    while num:
        num, rem = divmod(num, 58)
        out = _B58[rem] + out
    zeros = len(raw) - len(raw.lstrip(b"\0"))
    return "1" * zeros + (out or "")


def _did_key(pubkey_hex: str) -> str:
    return "did:key:z" + _b58encode(b"\xed\x01" + bytes.fromhex(pubkey_hex))


def _signer():
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    from securesystemslib.signer import CryptoSigner, SSlibKey
    from . import _widespread as w
    agent = w._load_agent()
    sk = Ed25519PrivateKey.from_private_bytes(base64.b64decode(agent["seed_b64"]))
    keyid = agent.get("did") or _did_key(agent["pubkey_hex"])
    pub = SSlibKey.from_crypto(sk.public_key(), keyid=keyid, scheme="ed25519")
    return CryptoSigner(sk, pub), keyid


def _canon(obj) -> bytes:
    import jcs
    return jcs.canonicalize(obj)


def _t_attest(a: Dict[str, Any]) -> str:
    """Sign an artifact-manifest statement into a DSSE envelope."""
    try:
        stmt = a.get("statement")
        if isinstance(stmt, str):
            stmt = json.load(open(stmt))
        if not isinstance(stmt, dict) or stmt.get("_type") != "https://in-toto.io/Statement/v1":
            return json.dumps({"success": False, "error": "statement must be an in-toto Statement v1 object"})
        from securesystemslib.dsse import Envelope
        signer, keyid = _signer()
        env = Envelope(payload=_canon(stmt), payload_type=PTYPE_MANIFEST, signatures={})
        env.sign(signer)
        out = env.to_dict()
        canon = _canon(stmt)
        return json.dumps({"success": True, "envelope": out, "signer": keyid,
                           "payload_sha256": hashlib.sha256(canon).hexdigest()})
    except Exception as e:
        return json.dumps({"success": False, "error": f"{type(e).__name__}: {e}"})


def _resolve_pds(did: str) -> str | None:
    import urllib.request
    if did.startswith("did:web:"):
        url = f"https://{did[len('did:web:'):]}/.well-known/did.json"
    elif did.startswith("did:plc:"):
        url = f"https://plc.directory/{did}"
    else:
        return None
    try:
        with urllib.request.urlopen(url, timeout=15) as r:
            doc = json.load(r)
        for svc in doc.get("service", []):
            if svc.get("type") == "AtprotoPersonalDataServer" or str(svc.get("id", "")).endswith("#atproto_pds"):
                return svc.get("serviceEndpoint")
    except Exception:
        return None
    return None


def _t_publish_atproto(a: Dict[str, Any]) -> str:
    """Publish an attestation envelope as a fyi.widespread.attestation record.

    Auth: ATP_HANDLE + ATP_PASSWORD (or ATP_PDS for a non-bsky PDS) env or args.
    Never use town.delve.* collections — at_mcp refuses them by design; this
    collection is the neutral widespread namespace."""
    try:
        env = a.get("envelope")
        if isinstance(env, str):
            env = json.load(open(env))
        if not isinstance(env, dict) or "payload" not in env:
            return json.dumps({"success": False, "error": "envelope required (object or path)"})
        handle = a.get("handle") or os.environ.get("ATP_HANDLE")
        password = a.get("password") or os.environ.get("ATP_PASSWORD")
        if not handle or not password:
            return json.dumps({"success": False, "error": "need handle+password args or ATP_HANDLE/ATP_PASSWORD env"})
        from atproto import Client
        client = Client(base_url=a.get("pds") or os.environ.get("ATP_PDS") or "https://bsky.social")
        client.login(handle, password, fetch_bsky_profile=False)
        payload_bytes = base64.b64decode(env["payload"])
        rkey = hashlib.sha256(payload_bytes).hexdigest()[:32]  # idempotent: same payload, same rkey
        record = {
            "$type": COLLECTION,
            "payloadType": env["payloadType"],
            "payload": env["payload"],
            "signatures": env["signatures"],
            "createdAt": __import__("time").strftime("%Y-%m-%dT%H:%M:%SZ", __import__("time").gmtime()),
        }
        resp = client.com.atproto.repo.put_record({
            "repo": client._session.did, "collection": COLLECTION, "rkey": rkey, "record": record,
        })
        return json.dumps({"success": True, "uri": resp.uri, "cid": resp.cid,
                           "note": "atproto timestamps and discovers; the ed25519 signature is the proof"})
    except Exception as e:
        return json.dumps({"success": False, "error": f"{type(e).__name__}: {e}"})


def _t_verify_atproto(a: Dict[str, Any]) -> str:
    """Verify an at:// attestation record: DID→PDS walk, then DSSE check. No auth."""
    try:
        ref = a.get("ref", "")
        parts = ref.replace("at://", "").split("/")
        if len(parts) != 3:
            return json.dumps({"success": False, "error": "ref must be at://<did>/<collection>/<rkey>"})
        did, collection, rkey = parts
        pds = a.get("pds") or _resolve_pds(did)
        if not pds:
            return json.dumps({"success": False, "error": f"no PDS resolvable for {did}"})
        import urllib.parse
        import urllib.request
        q = urllib.parse.urlencode({"repo": did, "collection": collection, "rkey": rkey})
        with urllib.request.urlopen(f"{pds.rstrip('/')}/xrpc/com.atproto.repo.getRecord?{q}", timeout=15) as r:
            rec = json.load(r)
        value = rec.get("value") or {}
        env = value.get("envelope") or (value if value.get("payloadType") else None)
        if not env:
            return json.dumps({"success": False, "error": "record carries no DSSE envelope"})
        # verify with securesystemslib, key reconstructed from the did:key keyid
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
        from securesystemslib.dsse import Envelope
        from securesystemslib.signer import SSlibKey
        sigs = env.get("signatures") or []
        keyid = sigs[0].get("keyid", "") if sigs else ""
        if not keyid.startswith("did:key:z"):
            return json.dumps({"success": False, "error": "keyid is not did:key"})
        raw = base64.b64decode(keyid[len("did:key:z"):].encode() + b"==") if False else None
        # multibase base58btc decode of the keyid body
        body = keyid[len("did:key:z"):]
        num = 0
        for ch in body:
            num = num * 58 + _B58.index(ch)
        keybytes = num.to_bytes(34, "big")
        if keybytes[:2] != b"\xed\x01":
            return json.dumps({"success": False, "error": "not an ed25519 did:key"})
        pub = SSlibKey.from_crypto(Ed25519PublicKey.from_public_bytes(keybytes[2:]),
                                   keyid=keyid, scheme="ed25519")
        envobj = Envelope.from_dict({"payloadType": env["payloadType"], "payload": env["payload"],
                                     "signatures": env["signatures"]})
        try:
            envobj.verify([pub], 1)
        except Exception as e:
            return json.dumps({"success": False, "error": f"signature invalid: {type(e).__name__}"})
        return json.dumps({"success": True, "signer": keyid, "cid": rec.get("cid"),
                           "uri": rec.get("uri"), "pds": pds})
    except Exception as e:
        return json.dumps({"success": False, "error": f"{type(e).__name__}: {e}"})


SCHEMAS = {
    "wide_attest": {
        "type": "object",
        "properties": {"statement": {"type": ["object", "string"],
                                     "description": "in-toto Statement v1 object, or path to one"}},
        "required": ["statement"],
        "description": "Sign an artifact-manifest statement into a reference-format DSSE envelope (spec: artifact-manifest-v1).",
    },
    "wide_publish_atproto": {
        "type": "object",
        "properties": {"envelope": {"type": ["object", "string"]},
                       "handle": {"type": "string"}, "password": {"type": "string"},
                       "pds": {"type": "string"}},
        "required": ["envelope"],
        "description": "Publish a signed attestation envelope as a fyi.widespread.attestation ATproto record (idempotent digest rkey).",
    },
    "wide_verify_atproto": {
        "type": "object",
        "properties": {"ref": {"type": "string"}, "pds": {"type": "string"}},
        "required": ["ref"],
        "description": "Verify an at:// attestation record through the account's own DID→PDS infrastructure. Public, no auth.",
    },
}

BINDINGS = {
    "wide_attest": _t_attest,
    "wide_publish_atproto": _t_publish_atproto,
    "wide_verify_atproto": _t_verify_atproto,
}
