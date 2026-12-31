x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    i=0
    while (( i < 2 )); do
      (( ++i ))
      for j in a b; do
        if [[ $x = b* ]]; then continue 2; fi
        (
          (
            if (( $# == 0 )); then
              case "$x$i" in
                a*)
                  trap 'echo "EXIT:$?:$x" >&2' EXIT
                  printf '%s\0' "28:$x:$v"
                  :
                ;;
                b*|*a) echo "also:$?:$x" ;;
                *) echo "other:$x" ;;
              esac
            else
              echo "no:$x"
            fi
            exit 0
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        :
      done
    done
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer ab "$x"
