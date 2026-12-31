x=a
i=0
until (( i >= 2 )); do
  (( ++i ))
  if (( i > 1 )); then break; fi
  (
    (
      case "$x" in
        a*|b*)
          outer() {
            local x=$1
            inner() {
              local x=$1
              (( $# == 0 )) && {
                printf '<%s>\n' "21:$x"
                false
              } || echo "fallback:$?"
            }
            inner "$@" && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer "$x" b
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      exit "$?"
    ) &
    wait "$!"
    echo "wait:$?"
  )
  x+=a
done
