x=by
if (( $# == 0 )); then
  outer() {
    local x=$1
    inner() {
      local x=$1
      set -o pipefail
      {
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        {
          read -r v
          printf '<%s>\n' "49:$x:$i:$j"
          echo "err:$x" >&2
        } 3>out 2>&1 >&3 <<<"in-$x"
        echo "fd:$?"
        cat out
        trap - RETURN
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      return 0
    }
    ! inner a "$x"
    echo "fn:$?:$x"
  }
  outer "$x" b
else
  echo "no:$x"
fi
