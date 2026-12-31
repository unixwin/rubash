x=ab
trap 'echo "ERR:$?:$x" >&2' ERR
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      read -r v
      (
        (
          v=$(
            (( n+=1 ))
            printf '%s\n' "18:$x"
            echo "err:$x" >&2
          )
          echo "sub:$?:$v"
          exit 3
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    } 2>out <<<"in-$x"
    echo "fd:$?"
    cat out
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer ab "$x"
trap - ERR
