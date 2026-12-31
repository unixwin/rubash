x=by
trap 'echo "RETURN:$?:$x"' RETURN
set -o pipefail
{
  if (( $# == 0 )); then
    for ((i=1;i<=2;i++)); do
      outer() {
        local x=$1
        inner() {
          local v=$x
          x+=z
          printf '%s\n' "81:$x"
          echo "err:$x" >&2
          return 0
        }
        inner "$@"
        echo "fn:$?:$x"
      }
      outer "$x" b
      if (( i == 2 )); then continue; fi
      x+=a
    done
  else
    echo "no:$x"
  fi
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
trap - RETURN
