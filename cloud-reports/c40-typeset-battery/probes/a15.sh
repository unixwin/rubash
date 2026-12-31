# Clear indexed elements through a star subscript and list the binding
declare -a tile=(red blue)
unset 'tile[*]'
declare -p tile
