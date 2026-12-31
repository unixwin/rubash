pack() { local item; read -r item; printf 'box/%s' "$item"; }
echo nut > >(pack)
