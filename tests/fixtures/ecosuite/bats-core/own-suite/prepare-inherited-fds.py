"""Prepare the optional Linux inheritance experiment on a private suite copy."""

import hashlib
from pathlib import Path
import shutil
import sys

source, dest = map(Path, sys.argv[1:])
fixture = Path("test/fixtures/bats/issue-205.bats")
data = (source / fixture).read_bytes()
if hashlib.sha256(data).hexdigest() != "2b1fad6fff00601624a990ac026e80bce0c76f4da1bd574e57468e7b52294270":
    raise SystemExit("unexpected issue-205 fixture, review the observation point")
if not Path("/proc/self/fd").is_dir():
    raise SystemExit("the inheritance experiment requires Linux procfs")

# Preserve the two original descriptor enumerations used to log and close
# fds. Only the third observation measures the exec boundary. In particular
# the job, disown, sleep, timing limit and both assertions stay upstream.
shutil.copytree(source, dest, symlinks=True)
shutil.copyfile(Path(__file__).with_name("inherited-fds.py"), dest / "inherited-fds.py")
text = data.decode()
text = text.replace("  close_non_std_fds\n  get_open_fds\n",
                    "  close_non_std_fds\n  get_open_fds inherited\n")
listing = '    ls -1 "/proc/$BASHPID/fd" >"$tmpfile"'
text = text.replace(listing, '''    if [[ ${1-} == inherited ]]; then
      python3 -I -S "$BATS_TEST_DIRNAME/../../../inherited-fds.py" >"$tmpfile" || return 1
    else
      ''' + listing.lstrip() + '''
    fi''')
(dest / fixture).write_text(text)
