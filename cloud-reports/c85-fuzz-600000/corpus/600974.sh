x=a
case "$x$i" in
  a*)
    set -o pipefail
    {
      set -E
      trap 'echo "ERR:$?:$x"' ERR
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          for ((i=1;i<=3;i++)); do
            x+=z
            printf '<%s>\n' "80:$x" >&2
            (( n % 2 ))
            if [[ $x = b* ]]; then break; fi
            echo "iter:$?:$i"
          done
          return 0
        }
        ! inner "$@"
        echo "fn:$?:$x"
      }
      outer bx
      trap - ERR
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
