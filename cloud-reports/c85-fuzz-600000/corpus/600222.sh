x=a
set -o pipefail
{
  for ((i=1;i<=2;i++)); do
    outer() {
      local x=$1
      inner() {
        local v=$x
        case "$x$i" in
          a|b?)
            x+=z
            printf '<%s>\n' "91:$x:$1:$#"
            echo "err:$x" >&2
          ;;
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        return 0
      }
      inner "$@"
      echo "fn:$?:$x"
    }
    outer "$x" b
    if [[ $x = b* ]]; then continue; fi
    echo "iter:$?:$i"
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
