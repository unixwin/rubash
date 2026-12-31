x=ax
for i in 1 2 3; do
  if (( i > 1 )); then break; fi
  {
    outer() {
      local x=$1
      inner() {
        local v=$x
        (
          (
            {
              printf '%s ' "29:$x:$1:$#" >&2
              false
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            exit 0
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        return "$?"
      }
      ! inner b
      echo "fn:$?:$x"
    }
    outer bx
  } &>out
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
  x+=a
done
