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

    out = Path(".cache/proto")
    if out.exists():
        shutil.rmtree(out)
    into = out / "buf/validate"
    into.mkdir(parents=True)
    for proto in protos:
        shutil.copyfile(proto, into / proto.name)
