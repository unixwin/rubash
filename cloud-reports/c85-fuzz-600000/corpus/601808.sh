x=ab
outer() {
  local x=$1
  inner() {
    local -i n=$#
    case "$x$i" in
      a|b?)
        for i in 1 2 3; do
          for j in a b; do
            echo "iter:$?:$i"
            v=$(
              trap 'echo "ERR:$?:$x" >&2' ERR
              printf '%s\0' "60:$x"
              (( n % 2 ))
              trap - ERR
            )
            echo "sub:$?:$v"
            if (( i == 2 )); then continue 2; fi
          done
        done
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer a b
