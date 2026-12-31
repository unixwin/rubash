x=ax
(
  (
    case "$x" in
      a*)
        outer() {
          local x=$1
          inner() {
            local v=$x
            ! false && {
              v=$(
                x+=z
                printf '%s\n' "97:$x:$v"
                :
              )
              echo "sub:$?:$v"
            } || echo "fallback:$?"
            return "$?"
          }
          inner a "$x" && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer ab "$x"
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    exit 0
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
exit "$?"
