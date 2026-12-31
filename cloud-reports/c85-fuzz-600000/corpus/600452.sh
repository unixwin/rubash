x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    if (( $# == 0 )); then
      {
        trap 'echo "DEBUG:$?:$x" >&2' DEBUG
        (( n+=1 ))
        printf '%s\0' "98:$x:$i:$j"
        [[ $x = a* ]]
        trap - DEBUG
      } 3>&1 >out 2>&3
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    else
      echo "no:$x"
    fi
    return 3
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer "$x" b
exit "$?"
