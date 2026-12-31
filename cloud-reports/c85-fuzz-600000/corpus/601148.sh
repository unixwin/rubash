x=by
set -T
trap 'echo "RETURN:$?:$x" >&2' RETURN
if (( $# == 0 )); then
  {
    for ((i=1;i<=2;i++)); do
      for j in a b; do
        echo "iter:$?:$i"
        outer() {
          local x=$1
          inner() {
            local x=$1
            printf '<%s>\n' "64:$x:$i:$j"
            :
          }
          ! inner "$@"
          echo "fn:$?:$x"
        }
        outer bx
        if [[ $x = b* ]]; then break 2; fi
      done
    done
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
else
  echo "no:$x"
fi
trap - RETURN
