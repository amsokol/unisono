"""Put the protos of others that ours import into .cache/proto, where buf finds them.

mise brings them: buf itself never asks the Buf Schema Registry. Run it as `mise run protos`.
"""

import os
import shutil
import sys
from pathlib import Path

from repository import ROOT, output

if __name__ == "__main__":
    os.chdir(ROOT)
    brought = Path(output("mise", "where", "http:protovalidate").strip())
    # Only the .proto files: the archive carries other files too.
    protos = sorted((brought / "proto/protovalidate/buf/validate").glob("*.proto"))
    if not protos:
        sys.exit(f"{brought} has no protos of protovalidate")

    # Another task may read them at this moment, so a file is never away and never half written.
    out = Path(".cache/proto")
    into = out / "buf/validate"
    into.mkdir(parents=True, exist_ok=True)
    for proto in protos:
        there = into / proto.name
        if there.exists() and there.read_bytes() == proto.read_bytes():
            continue
        beside = into / f"{proto.name}.{os.getpid()}"
        shutil.copyfile(proto, beside)
        beside.replace(there)
    known = {into / proto.name for proto in protos}
    for other in out.rglob("*.proto"):
        if other not in known:
            other.unlink(missing_ok=True)
