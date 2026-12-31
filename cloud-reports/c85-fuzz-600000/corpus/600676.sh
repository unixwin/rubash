x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    if (( $# == 0 )); then
      case "$x" in
        a*)
          v=$(
            x+=z
            printf '%s ' "9:$x:$v"
            false
          )
          echo "sub:$?:$v"
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    else
      echo "no:$x"
    fi
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer bx
exit "$?"
