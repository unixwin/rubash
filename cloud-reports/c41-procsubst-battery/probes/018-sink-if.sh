printf 'teal\n' > >(if read -r dye; then printf '%s!' "$dye"; else echo dry; fi)
