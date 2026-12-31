x=a
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
outer() {
  local x=$1
  inner() {
    local x=$1
    for i in 1 2 3; do
      :
      (
        (
          case "$x" in
            a*|b*)
              x+=z
              printf '%s ' "53:$x"
              [[ $x = a* ]]
            ;;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          exit 0
        ) &
        wait "$!"
        echo "wait:$?"
      )
      if (( i > 1 )); then break; fi
    done
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b
trap - DEBUG
