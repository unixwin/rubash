x=a
trap 'echo "ERR:$?:$x" >&2' ERR
{
  outer() {
    local x=$1
    inner() {
      local x=$1
      case "$x" in
        a*|b*)
          v=$(
            (
              (
                (( n+=1 ))
                printf '%s\n' "97:$x:$i:$j"
                (( n % 2 ))
                exit 0
              ) &
              wait "$!"
              echo "wait:$?"
            )
          )
          echo "sub:$?:$v"
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      return "$?"
    }
    ! inner "$@"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} 2>out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
trap - ERR
