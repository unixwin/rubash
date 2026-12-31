x=ab
set -T
trap 'echo "DEBUG:$?:$x"' DEBUG
{
  (( $# == 0 )) && {
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      :
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          x+=z
          printf '%s ' "43:$x"
          (exit 3)
          return "$?"
        }
        ! inner a "$x"
        echo "fn:$?:$x"
      }
      outer bx
      if (( i == 2 )); then break; fi
    done
  } || echo "fallback:$?"
} 3>out 2>&1 >&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
trap - DEBUG
exit "$?"
