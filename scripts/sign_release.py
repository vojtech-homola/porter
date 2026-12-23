"""Sign the same manifest for the Rust updater and OpenSSH-based installers."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from cryptography.hazmat.primitives import serialization as keys
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

parser = argparse.ArgumentParser()
parser.add_argument("--test", action="store_true", help="use a disposable key for a dry run")
args = parser.parse_args()
root = Path(__file__).resolve().parents[1]
public = keys.load_pem_public_key((root / "assets/update-key.pem").read_bytes())


def signer(key):
    return b"porter " + key.public_bytes(keys.Encoding.OpenSSH, keys.PublicFormat.OpenSSH)


for installer in ("install.sh", "install.ps1"):
    if signer(public) not in (root / installer).read_bytes():
        raise SystemExit(f"Wrong release key in {installer}")

if args.test:
    private = Ed25519PrivateKey.generate()
    public = private.public_key()
else:
    secret = os.environ.pop("UPDATE_KEY", "")
    if not secret:
        raise SystemExit("Set PORTER_UPDATE_KEY in the GitHub release environment before publishing.")
    private = keys.load_pem_private_key(secret.encode(), password=None)

manifest = Path("SHA256SUMS").read_bytes()
signature = private.sign(manifest)
public.verify(signature, manifest)
Path("SHA256SUMS.sig").write_bytes(signature)

# ssh-keygen requires a key file in OpenSSH format. Keep it outside the artifacts.
with tempfile.TemporaryDirectory() as tmp:
    key = Path(tmp) / "key"
    key.touch(mode=0o600)
    key.write_bytes(private.private_bytes(
        keys.Encoding.PEM, keys.PrivateFormat.OpenSSH, keys.NoEncryption()
    ))
    allowed = Path(tmp) / "signers"
    allowed.write_bytes(signer(public) + b"\n")
    with open("SHA256SUMS.ssh", "wb") as out:
        subprocess.run(["ssh-keygen", "-Y", "sign", "-f", key, "-n", "porter-release"],
                       input=manifest, stdout=out, check=True)
    subprocess.run(["ssh-keygen", "-Y", "verify", "-f", allowed, "-I", "porter",
                    "-n", "porter-release", "-s", "SHA256SUMS.ssh"], input=manifest, check=True)
