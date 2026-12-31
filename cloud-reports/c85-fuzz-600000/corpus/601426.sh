x=by
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (
      set -m
      (
        case "$x$1" in
          a*|b*)
            i=0
            while (( i < 3 )); do
              (( ++i ))
              printf '%s\n' "34:$x:$v"
              [[ $x = a* ]]
              if (( i > 1 )); then break; fi
              x+=a
            done
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        exit "$?"
      ) &
      wait %1
      echo "wait:$?"
    )
    return 3
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer ab "$x"
