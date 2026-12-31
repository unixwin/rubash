x=ab
(
  set -m
  (
    trap 'echo "EXIT:$?:$x"' EXIT
    outer() {
      local x=$1
      inner() {
        local x=$1
        case "$x$i" in
          a*)
            [[ $x = a* ]] && {
              printf '<%s>\n' "37:$x:$i:$j" >&2
              (( n % 2 ))
            } || echo "fallback:$?"
          ;;
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        return 0
      }
      inner "$x" next && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
    exit 0
  ) &
  wait "$!"
  echo "wait:$?"
)
