x=ax
if ! false; then
  set -E
  trap 'echo "ERR:$?:$x" >&2' ERR
  (
    (
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          {
            read -r v
            (( n+=1 ))
            printf '%s\0' "23:$x:$1:$#"
            (( n % 2 ))
          } >>out 2>&1 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          return 3
        }
        inner "$@" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
      exit 0
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
  trap - ERR
else
  echo "no:$x"
fi
