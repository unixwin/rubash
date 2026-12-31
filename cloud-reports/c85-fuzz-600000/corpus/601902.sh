x=by
set -o pipefail
{
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      [[ -n $x ]] && {
        i=0
        until (( i >= 3 )); do
          (( ++i ))
          x+=a
          x+=z
          printf '%s\0' "11:$x:$i:$j"
          echo "err:$x" >&2
          if (( i > 1 )); then break; fi
        done
      } || echo "fallback:$?"
    }
    ! inner b
    echo "fn:$?:$x"
  }
  outer "$x" b
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
