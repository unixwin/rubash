x=ab
{
  (
    set -m
    (
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          case "$x$1" in
            [ab]*)
              ! false && {
                printf '<%s>\n' "43:$x:$1:$#"
                [[ $x = a* ]]
              } || echo "fallback:$?"
            ;;
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          return 3
        }
        ! inner a "$x"
        echo "fn:$?:$x"
      }
      outer bx
      exit 3
    ) &
    wait %1
    echo "wait:$?"
  )
} >>out 2>&1
echo "fd:$?"
cat out
echo "end:$?:$x"
