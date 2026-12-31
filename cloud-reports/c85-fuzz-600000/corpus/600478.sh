x=ab
{
  for ((i=1;i<=2;i++)); do
    for j in a b; do
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          case "$x$1" in
            a*|b*)
              if [[ $x = a* ]]; then
                printf '%s\0' "16:$x:$i:$j"
                echo "err:$x" >&2
              else
                echo "no:$x"
              fi
            ;;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          return 0
        }
        inner "$@"
        echo "fn:$?:$x"
      }
      outer "$x" b
      if [[ $x = b* ]]; then break 2; fi
      x+=a
    done
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
