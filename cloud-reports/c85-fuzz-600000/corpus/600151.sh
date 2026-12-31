x=b
v=$(
  (
    (
      case "$x$1" in
        a*|b*)
          trap 'echo "DEBUG:$?:$x"' DEBUG
          ! false && {
            outer() {
              local x=$1
              inner() {
                local x=$1
                printf '%s\n' "89:$x" >&2
                (( n % 2 ))
                return "$?"
              }
              inner a "$x" && echo "yes:$x"
              echo "fn:$?:$x"
            }
            outer "$x" b
          } || echo "fallback:$?"
          trap - DEBUG
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
)
echo "sub:$?:$v"
exit "$?"
