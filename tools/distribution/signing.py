"""Detached Ed25519 signatures over exact manifest bytes; no credentials in build jobs."""
import base64
import os

from .build import require


def verify(path, encoded=None):
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
    from cryptography.hazmat.primitives.serialization import load_der_public_key

    public = load_der_public_key(base64.b64decode(encoded or os.environ['UPDATE_PUBLIC_KEY'], validate=True))
    require(isinstance(public, Ed25519PublicKey), 'Expected Ed25519 public key')
    public.verify(path.with_suffix('.json.sig').read_bytes(), path.read_bytes())


def sign(paths, encoded=None, *, test=False):
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    from cryptography.hazmat.primitives.serialization import (
        Encoding,
        PublicFormat,
        load_der_private_key,
    )

    if test:
        key = Ed25519PrivateKey.generate()
    else:
        key = load_der_private_key(base64.b64decode(os.environ['UPDATE_PRIVATE_KEY'], validate=True), password=None)
    require(isinstance(key, Ed25519PrivateKey), 'Expected Ed25519 private key')
    public = key.public_key().public_bytes(Encoding.DER, PublicFormat.SubjectPublicKeyInfo)
    if test:
        encoded = base64.b64encode(public)
        (paths[0].parent / 'test-public-key.txt').write_bytes(encoded)
    else:
        require(encoded and public == base64.b64decode(encoded, validate=True), 'Signing key mismatch')
    for path in paths:
        path.with_suffix('.json.sig').write_bytes(key.sign(path.read_bytes()))
        verify(path, encoded)
