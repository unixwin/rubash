x=a
outer() {
  local x=$1
  inner() {
    local v=$x
    trap 'echo "ERR:$?:$x"' ERR
    {
      read -r v
      (
        (
          x+=z
          printf '<%s>\n' "3:$x:$1:$#"
          [[ $x = a* ]]
          exit 3
        ) &
        wait
        echo "wait:$?"
      )
    } 3>&1 >out 2>&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    trap - ERR
    return "$?"
  }
  inner a "$x" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
echo "end:$?:$x"
