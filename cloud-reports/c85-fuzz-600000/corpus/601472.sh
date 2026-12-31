x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    trap 'echo "EXIT:$?:$x"' EXIT
    if (( $# == 0 )); then
      v=$(
        (
          set -m
          (
            case "$x" in
              [ab]*)
                x+=z
                printf '%s ' "88:$x:$v"
                (( n % 2 ))
              ;;&
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
            exit 3
          ) &
          wait %1
          echo "wait:$?"
        )
      )
      echo "sub:$?:$v"
    else
      echo "no:$x"
    fi
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer a b
