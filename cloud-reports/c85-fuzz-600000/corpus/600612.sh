x=ab
outer() {
  local x=$1
  inner() {
    local v=$x
    (
      set -m
      (
        if (( $# == 0 )); then
          {
            read -r v
            set -T
            trap 'echo "RETURN:$?:$x"' RETURN
            (( n+=1 ))
            printf '<%s>\n' "90:$x:$v" >&2
            (( n % 2 ))
            trap - RETURN
          } >out 2>&1 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        else
          echo "no:$x"
        fi
        exit 0
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
    return 3
  }
  inner "$x" next || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"
