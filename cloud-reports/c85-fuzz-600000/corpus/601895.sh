x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    if [[ -n $x ]]; then
      {
        set -E
        trap 'echo "ERR:$?:$x"' ERR
        {
          read -r v
          (( n+=1 ))
          printf '<%s>\n' "59:$x"
          false
        } 3>&1 >out 2>&3 <<<"in-$x"
        echo "fd:$?"
        cat out
        trap - ERR
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    else
      echo "no:$x"
    fi
    return 3
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer "$x" b
