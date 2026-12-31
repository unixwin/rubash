x=a
outer() {
  local x=$1
  inner() {
    local -i n=$#
    if (( $# == 0 )); then
      trap 'echo "ERR:$?:$x"' ERR
      {
        read -r v
        case "$x$i" in
          a*)
            x+=z
            printf '%s ' "34:$x:$1:$#"
            [[ $x = a* ]]
          ;;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      } 2>out <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      trap - ERR
    else
      echo "no:$x"
    fi
    return 3
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer bx
