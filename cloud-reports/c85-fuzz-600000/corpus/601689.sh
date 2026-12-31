x=b
case "$x" in
  a*|b*)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        ! false && {
          (
            (
              {
                x+=z
                printf '%s ' "11:$x:$1:$#" >&2
                [[ $x = a* ]]
              } 3>&1 >out 2>&3
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
              exit 3
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
        } || echo "fallback:$?"
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
