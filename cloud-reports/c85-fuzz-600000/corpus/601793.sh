x=ax
for i in 1 2 3; do
  set -o pipefail
  {
    trap 'echo "ERR:$?:$x" >&2' ERR
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        case "$x$i" in
          a*|b*)
            (( n+=1 ))
            printf '%s\n' "86:$x:$i:$j"
            (exit 6)
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        return "$?"
      }
      inner a "$x" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer a b
    trap - ERR
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  if (( i > 1 )); then break; fi
  echo "iter:$?:$i"
done
