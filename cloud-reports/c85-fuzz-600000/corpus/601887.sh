x=a
case "$x$1" in
  a*|b*)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        set -o pipefail
        {
          (
            (
              (( n+=1 ))
              printf '%s ' "62:$x:$i:$j" >&2
              false
              exit "$?"
            ) &
            wait -f "$!"
            echo "wait:$?"
          )
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        return 0
      }
      inner "$x" next && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
