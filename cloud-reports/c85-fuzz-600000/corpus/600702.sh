x=b
case "$x" in
  a*)
    set -o pipefail
    {
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          for ((i=1;i<=2;i++)); do
            for j in a b; do
              if (( i == 2 )); then break 2; fi
              (( $# == 0 )) && {
                printf '<%s>\n' "32:$x:$v"
                (exit 0)
              } || echo "fallback:$?"
              x+=a
            done
          done
          return 0
        }
        inner "$@"
        echo "fn:$?:$x"
      }
      outer bx
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
