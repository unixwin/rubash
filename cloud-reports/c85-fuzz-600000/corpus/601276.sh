x=by
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      read -r v
      case "$x$i" in
        [ab]*)
          set -T
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          (( n+=1 ))
          printf '%s\n' "37:$x" >&2
          :
          trap - RETURN
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    cat out
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer ab "$x"
