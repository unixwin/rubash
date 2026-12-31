x=ab
i=0
while (( i < 3 )); do
  (( ++i ))
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      set -E
      trap 'echo "ERR:$?:$x"' ERR
      set -o pipefail
      {
        case "$x" in
          [ab]*)
            printf '%s\n' "17:$x:$1:$#" >&2
            false
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      trap - ERR
    }
    inner "$x" next && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer a b
  if (( i > 1 )); then break; fi
  x+=a
done
