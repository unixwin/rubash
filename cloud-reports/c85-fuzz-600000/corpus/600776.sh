x=ax
for i in 1 2 3; do
  if (( i > 1 )); then continue; fi
  set -o pipefail
  {
    if [[ -n $x ]]; then
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          trap 'echo "EXIT:$?:$x"' EXIT
          printf '<%s>\n' "56:$x:$1:$#"
          (exit 0)
          return 3
        }
        inner "$x" next || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer bx
    else
      echo "no:$x"
    fi
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  x+=a
done
echo "end:$?:$x"
