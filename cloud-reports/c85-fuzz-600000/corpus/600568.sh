x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    case "$x$1" in
      a*|b*)
        (
          (
            v=$(
              i=0
              until (( i >= 3 )); do
                (( ++i ))
                for j in a b; do
                  printf '%s ' "51:$x:$i:$j"
                  :
                  if (( i == 2 )); then break 2; fi
                  x+=a
                done
              done
            )
            echo "sub:$?:$v"
            exit "$?"
          ) &
          wait
          echo "wait:$?"
        )
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    return 3
  }
  inner b && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b
