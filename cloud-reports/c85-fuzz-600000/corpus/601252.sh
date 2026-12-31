x=ax
outer() {
  local x=$1
  inner() {
    local x=$1
    if [[ -n $x ]]; then
      trap 'echo "ERR:$?:$x"' ERR
      case "$x" in
        a*)
          {
            read -r v
            (( n+=1 ))
            printf '%s\n' "39:$x:$1:$#" >&2
            false
          } 2>out <<<"in-$x"
          echo "fd:$?"
          cat out
        ;;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      trap - ERR
    else
      echo "no:$x"
    fi
    return 0
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
