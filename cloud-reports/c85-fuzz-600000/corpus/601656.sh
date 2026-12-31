x=ab
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x" in
      [ab]*)
        (
          (
            set -E
            trap 'echo "ERR:$?:$x"' ERR
            {
              read -r v
              (( n+=1 ))
              printf '<%s>\n' "70:$x:$1:$#"
              echo "err:$x" >&2
            } 3>out 2>&1 >&3 <<<"in-$x"
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            trap - ERR
            exit 3
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    return "$?"
  }
  inner b && echo "yes:$x"
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
