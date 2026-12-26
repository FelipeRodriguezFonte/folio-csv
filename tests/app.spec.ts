import { test, expect } from '@playwright/test'
import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process'
import { createInterface } from 'node:readline'
import { mkdirSync, writeFileSync, appendFileSync, rmSync } from 'node:fs'

let child: ChildProcessWithoutNullStreams
const large = process.cwd() + '/.build/large-test.csv'
const orders = process.env.FOLIO_5GB
const delimited = process.cwd() + '/.build/Separadores.dat'
test.beforeEach(async ({ page }, testInfo) => {
  const big = testInfo.title.includes('archivo grande')
  const file = big ? large : testInfo.title.includes('5 GB') ? orders : undefined
  mkdirSync('.build', { recursive: true })
  if (big) {
    writeFileSync(large, 'ID;Ciudad;Importe;Texto\r\n')
    for (let b = 0; b < 100; b++) {
      let chunk = ''
      for (let i = 0; i < 10000; i++) {
        const id = b * 10000 + i
        chunk += id + ';' + (id % 2 ? 'Sevilla' : 'Vigo') + ';' + (id % 250) + ',50;"uno;dos\ntres"\r\n'
      }
      appendFileSync(large, chunk)
    }
  }
  child = spawn('src-tauri/target/release/examples/bridge', [], { stdio: 'pipe' })
  const queue: ((reply: object) => void)[] = []
  createInterface({ input: child.stdout }).on('line', (line) => queue.shift()?.(JSON.parse(line)))
  await page.exposeFunction(
    'engine',
    (request: object) =>
      new Promise((resolve) => {
        queue.push(resolve)
        if (file && (request as any).action === 'open') (request as any).path = file
        child.stdin.write(JSON.stringify(request) + '\n')
      }),
  )
  await page.addInitScript((picked) => {
    Object.defineProperty(window, '__TAURI_INTERNALS__', {
      value: {
        invoke: async (method: string, args: any) => {
          if (method === 'pick') return [picked]
          if (method === 'export_diff') {
            ;(window as any).__diffSave = args
            return 'Diferencias.tsv'
          }
          if (method === 'export_join') {
            ;(window as any).__joinSave = args
            return {
              path: 'Union_JOIN.csv',
              result: {
                columns: [],
                matchedRows: 1,
                unmatchedA: 0,
                unmatchedB: 0,
                outputRows: 1,
                manyToManyKeys: 0,
              },
            }
          }
          if (method === 'export_pivot') {
            ;(window as any).__pivotSave = args
            return { path: 'Tabla_Dinamica.csv', count: 2 }
          }
          if (method === 'export_chart_svg') {
            ;(window as any).__svgSave = args
            return '/tmp/Grafico_bar.svg'
          }
          if (method === 'export_concat') {
            ;(window as any).__concatSave = args
            return {
              path: 'Union.csv',
              result: { columns: [], omittedColumns: [], outputRows: 2, duplicatesRemoved: 0 },
            }
          }
          if (method === 'export_split') {
            ;(window as any).__splitSave = args
            return {
              directory: '/tmp/salida',
              result: { filesCreated: 2, totalRows: 4, files: [], listTruncated: false },
            }
          }
          if (method === 'export_audit') {
            ;(window as any).__auditSave = args
            return { path: 'Auditoria_Calidad.csv', count: 3 }
          }
          if (method === 'export_validation') {
            ;(window as any).__validationSave = args
            return { path: 'Incidencias_Validacion.json', count: 1 }
          }
          if (method === 'save_recipe_file') {
            ;(window as any).__recipeSave = args
            return '/tmp/receta.json'
          }
          if (method === 'load_recipe_file') {
            return {
              version: 1,
              name: 'Importada',
              description: '',
              steps: [{ kind: 'transform_column', column: 'Nombre', op: 'upper' }],
            }
          }
          if (method === 'run_recipe_batch') {
            ;(window as any).__batchSave = args
            return {
              directory: '/tmp/lote',
              result: {
                totalFiles: 1,
                succeeded: 1,
                failed: 0,
                files: [
                  {
                    inputName: 'Separadores.dat',
                    outputName: 'Separadores_procesado.csv',
                    ok: true,
                    rowsIn: 2,
                    rowsOut: 2,
                    stepsApplied: 1,
                    error: null,
                  },
                ],
              },
            }
          }
          if (method === 'export_sql') {
            ;(window as any).__sqlSave = args
            return { path: `/tmp/Resultado_SQL.${args.format}`, count: 2 }
          }
          const result = await (window as any).engine(args.request)
          if (result.error) throw new Error(result.error)
          return result.data
        },
      },
    })
  }, delimited)
  page.on('pageerror', (e) => console.error('UI', e))
  await page.goto('/')
  if (!file) await expect(page.getByText('PED-34850', { exact: true })).toBeVisible()
})
test.afterEach(() => {
  child.kill()
  rmSync(large, { force: true })
  rmSync(delimited, { force: true })
})
test('tabla, filtros combinados y vistas', async ({ page }) => {
  await page.screenshot({ path: '.build/main.png' })
  await page.getByRole('button', { name: 'Filtros', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Columna', { exact: true }).selectOption({ label: 'Ciudad' })
  await dialog.getByLabel('Valor', { exact: true }).fill('madrid')
  await dialog.getByText('Añadir condición').click()
  await dialog.getByLabel('Columna', { exact: true }).nth(1).selectOption({ label: 'Importe' })
  await dialog.getByLabel('Operador').nth(1).selectOption('gt')
  await dialog.getByLabel('Valor', { exact: true }).nth(1).fill('500')
  await dialog.getByText('Añadir grupo').click()
  await dialog.getByLabel('Columna', { exact: true }).nth(2).selectOption({ label: 'Estado' })
  await dialog.getByLabel('Valor', { exact: true }).nth(2).fill('entregado')
  await page.screenshot({ path: '.build/filters.png' })
  await dialog.getByText('Aplicar filtros').click()
  await expect(page.locator('.resultcount')).toContainText('de 24.850')
  await expect(page.locator('.statusbar .query-time')).toHaveAccessibleName(/^Filtro .+ (ms|s)$/)
  await expect(page.locator('.tr').first()).toContainText('Madrid')
  await expect(page.locator('.tr').first()).toContainText('Entregado')
  await page.getByText('Guardar vista', { exact: true }).click()
  await page.getByPlaceholder('Mi vista').fill('Favoritos')
  await page.getByRole('button', { name: 'Guardar', exact: true }).click()
  await expect(page.getByText('Favoritos')).toBeVisible()
  await page.getByText('Todas las filas').click()
  await expect(page.locator('.resultcount')).toHaveText('24.850 filas')
  await expect(page.locator('.query-time')).toHaveCount(0)
  await page.getByText('Favoritos').click()
  await expect(page.locator('.resultcount')).toContainText('de 24.850')
  await expect(page.locator('.query-time')).toContainText('Filtro')
  await expect(page.locator('.query-time')).toHaveAttribute('data-mode', 'cache')
})
test('edición, deshacer, rehacer, búsqueda y navegación', async ({ page }) => {
  await page.getByText('PED-34850', { exact: true }).dblclick()
  const input = page.getByLabel('Editar celda')
  await input.fill('Mi pedido editado')
  await input.press('Enter')
  await expect(page.getByText('Mi pedido editado')).toBeVisible()
  await page.getByTitle(/Deshacer/).click()
  await expect(page.getByText('PED-34850', { exact: true })).toBeVisible()
  await page.getByTitle('Rehacer').click()
  await expect(page.getByText('Mi pedido editado')).toBeVisible()
  await page.getByLabel('Buscar en la tabla').fill('Mi pedido editado')
  await expect(page.locator('.resultcount')).toContainText('1 de 24.850')
  await page.getByTitle('Borrar búsqueda').click()
  await expect(page.locator('.resultcount')).toHaveText('24.850 filas')
  await page.getByTitle(/Ir a fila/).click()
  await page.getByRole('spinbutton').fill('24850')
  await page.getByText('Ir a la fila', { exact: true }).click()
  await expect(page.getByText('PED-10001', { exact: true })).toBeVisible()
  await expect(page.getByRole('row').count()).resolves.toBeLessThan(35)
})
test('ordenación, ocultar columnas, ventana pequeña y tema', async ({ page }) => {
  await page.getByTitle('Más de 500 €', { exact: true }).click()
  await expect(page.locator('.resultcount')).toContainText('de 24.850')
  await expect(page.locator('.query-time')).toContainText('Filtro y orden')
  await expect(page.locator('.tr').first()).toContainText('6245,00')
  await page.getByTitle('Columnas', { exact: true }).click()
  await page.locator('.columns').getByText('Cliente', { exact: true }).click()
  await page.getByTitle('Columnas', { exact: true }).click()
  await expect(page.getByRole('columnheader', { name: 'Cliente' })).not.toBeVisible()
  await page.getByText('Preferencias', { exact: true }).click()
  await page.getByLabel('Apariencia').selectOption('dark')
  await page.getByText('Listo', { exact: true }).click()
  await page.setViewportSize({ width: 840, height: 600 })
  await expect(page.locator('.query-time b')).toBeInViewport()
  await page.screenshot({ path: '.build/small.png' })
  await page.getByTitle('Ocultar panel lateral').click()
  await expect(page.getByTitle('Mostrar panel lateral')).toBeVisible()
})
test('archivo grande, desplazamiento, salto y edición dentro del filtro', async ({ page }) => {
  await expect(page.locator('.resultcount')).toHaveText('1.000.000 filas')
  await page.getByTitle(/Ir a fila/).click()
  await page.getByRole('spinbutton').fill('900001')
  await page.getByText('Ir a la fila', { exact: true }).click()
  await expect(page.getByText('900000', { exact: true })).toBeInViewport()
  await page.mouse.move(600, 440)
  await page.mouse.wheel(0, 120)
  await expect(page.locator('.statusbar')).toContainText('Fila 900.004')
  await page.getByLabel('Buscar en la tabla').fill('999999')
  await expect(page.locator('.resultcount')).toHaveText('1 de 1.000.000 filas')
  await page.getByRole('gridcell', { name: 'Sevilla' }).dblclick()
  await page.getByLabel('Editar celda').fill('Madrid')
  await page.getByLabel('Editar celda').press('Enter')
  await expect(page.getByRole('gridcell', { name: 'Madrid' })).toBeVisible()
  await page.getByTitle('Borrar búsqueda').click()
  await expect(page.locator('.resultcount')).toHaveText('1.000.000 filas')
  await page.getByTitle(/Ir a fila/).click()
  await page.getByRole('spinbutton').fill('1000000')
  await page.getByText('Ir a la fila', { exact: true }).click()
  await expect(page.locator('.tr').last()).toContainText('Madrid')
  await expect(page.getByText('999999', { exact: true })).toBeInViewport()
  expect(await page.getByRole('row').count()).toBeLessThan(35)
})
test('conserva las reglas al corregir rangos y permite elegir valores', async ({ page }) => {
  await page.getByRole('button', { name: 'Filtros', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Columna', { exact: true }).selectOption({ label: 'Importe' })
  await dialog.getByLabel('Operador').selectOption('between')
  await dialog.getByLabel('Valor', { exact: true }).fill('500')
  await dialog.getByLabel('Hasta').fill('5')
  await dialog.getByText('Aplicar filtros').click()
  await expect(dialog.getByRole('alert')).toContainText('límite')
  await expect(dialog.getByLabel('Valor', { exact: true })).toHaveValue('500')
  await dialog.getByLabel('Hasta').fill('1200')
  await dialog.getByText('Añadir condición').click()
  await dialog.getByLabel('Columna', { exact: true }).nth(1).selectOption({ label: 'Ciudad' })
  await dialog.getByLabel('Operador').nth(1).selectOption('in')
  await dialog.getByText('Elegir', { exact: true }).click()
  await dialog.getByRole('button', { name: 'Madrid', exact: true }).click()
  await dialog.getByRole('button', { name: 'Vigo', exact: true }).click()
  await dialog.getByText('Aplicar filtros').click()
  await expect(page.locator('.resultcount')).toContainText('de 24.850')
  await expect(page.locator('.tr').first()).toContainText(/Madrid|Vigo/)
})

test('el cronómetro conserva la última consulta si se cancela la siguiente', async ({ page }) => {
  const clock = page.locator('.statusbar .query-time')
  const search = page.getByLabel('Buscar en la tabla')
  await expect(clock).toHaveCount(0)
  await search.fill('texto-inexistente-3856')
  await expect(page.locator('.resultcount')).toHaveText('0 de 24.850 filas')
  const previous = await clock.innerText()
  await page.evaluate(() => {
    // Simulate cancellation because the test bridge handles requests serially.
    const host = (window as any).__TAURI_INTERNALS__
    const invoke = host.invoke
    let cancel: () => void
    host.invoke = (cmd: string, args: any) => {
      if (args.request.action === 'query') {
        return new Promise((_, reject) => {
          cancel = () => reject(new Error('Operación cancelada.'))
        })
      }
      if (args.request.action === 'cancel') {
        cancel()
        return Promise.resolve()
      }
      return invoke(cmd, args)
    }
  })
  await search.fill('Madrid')
  await expect(page.getByRole('timer')).toContainText('En curso')
  await expect(clock.locator('b')).toHaveText(/0,[2-9] s|[1-9]\d*,\d s/)
  await page.getByRole('button', { name: 'Cancelar', exact: true }).click()
  await expect(page.getByRole('timer')).toHaveCount(0)
  expect(await clock.innerText()).toBe(previous)
  await expect(search).toHaveValue('texto-inexistente-3856')
})

if (orders) {
  test('tiempo del filtro de referencia en los pedidos de 5 GB', async ({ page }) => {
    test.setTimeout(120000)
    const result = page.locator('.resultcount')
    const clock = page.locator('.statusbar .query-time')
    await expect(result).toHaveText('34.379.765 filas', { timeout: 60000 })
    await page.getByRole('button', { name: 'Filtros', exact: true }).click()
    const dialog = page.getByRole('dialog')
    const rules = [
      ['Ciudad', 'eq', 'Madrid'],
      ['Estado', 'eq', 'En tránsito'],
      ['Importe', 'gte', '500'],
    ]
    for (const [i, [column, op, value]] of rules.entries()) {
      if (i) await dialog.getByText('Añadir condición').click()
      await dialog.getByLabel('Columna', { exact: true }).nth(i).selectOption({ label: column })
      await dialog.getByLabel('Operador').nth(i).selectOption(op)
      await dialog.getByLabel('Valor', { exact: true }).nth(i).fill(value)
    }
    await dialog.getByText('Aplicar filtros').click()
    await expect(page.getByRole('timer')).toContainText('En curso')
    await expect(result).toHaveText('152.897 de 34.379.765 filas', { timeout: 60000 })
    await expect(clock).toHaveAccessibleName(/^Filtro (?:\d+,\d\d s|\d+ ms)$/)
    await expect(clock).toHaveAttribute('data-mode', 'parallel')
    await expect(clock).toHaveAttribute('title', /34\.379\.765 filas evaluadas/)
    await expect(page.locator('.tr').first()).toContainText('Madrid')
    await expect(page.locator('.tr').first()).toContainText('PED-00000077')
    console.log('Filtro sin caché', await clock.locator('b').innerText())
    await page.screenshot({ path: '.build/tiempo-pedidos.png' })
    await page.getByTitle('Cambiar opciones de lectura').click()
    await expect(dialog.locator('.widthtag')).toHaveText('17 columnas')
    await expect(dialog.getByRole('table')).toContainText('PED-00000001')
    await dialog.getByLabel('Separador', { exact: true }).selectOption(':')
    await expect(dialog.locator('.widthtag')).toHaveText('1 columna')
    await dialog.getByLabel('Separador', { exact: true }).selectOption('')
    await expect(dialog.locator('.previewsummary')).toContainText('Detectado · Punto y coma')
    await page.screenshot({ path: '.build/preview-pedidos.png' })
    await dialog.getByRole('button', { name: 'Cancelar' }).click()
    await expect(result).toHaveText('152.897 de 34.379.765 filas')
    await expect(clock).toHaveAttribute('data-mode', 'parallel')
    await page.setViewportSize({ width: 800, height: 540 })
    await expect(clock.locator('b')).toBeInViewport()
    await expect(page.getByTitle('Cambiar opciones de lectura')).toBeInViewport({ ratio: 1 })
    await page.screenshot({ path: '.build/tiempo-pedidos-compacta.png' })
    await page.setViewportSize({ width: 1390, height: 870 })
    const reopen = async () => page.getByRole('button', { name: /^Filtros/ }).click()
    await reopen()
    await dialog.getByText('Aplicar filtros').click()
    await expect(clock).toHaveAttribute('data-mode', 'cache')
    await expect(result).toHaveText('152.897 de 34.379.765 filas')
    console.log('Repetición', await clock.locator('b').innerText())
    await reopen()
    await dialog.getByText('Añadir condición').click()
    await dialog.getByLabel('Columna', { exact: true }).nth(3).selectOption({ label: 'Canal' })
    await dialog.getByLabel('Operador').nth(3).selectOption('eq')
    await dialog.getByLabel('Valor', { exact: true }).nth(3).fill('Web')
    await dialog.getByText('Aplicar filtros').click()
    await expect(result).toHaveText('35.738 de 34.379.765 filas', { timeout: 60000 })
    await expect(clock).toHaveAttribute('data-mode', 'incremental')
    await expect(clock).toHaveAttribute('title', /152\.897 filas evaluadas/)
    console.log('Refinar con Canal Web', await clock.locator('b').innerText())
    await page.screenshot({ path: '.build/tiempo-incremental.png' })
    const btn = (name: string) => page.getByRole('button', { name, exact: true })
    await btn('Añadir').click()
    await btn('Añadir columna').click()
    await dialog.getByLabel('Nombre de la columna').fill('Revisión')
    await dialog.getByLabel('Posición').selectOption('0')
    await dialog.getByLabel('Valor inicial (opcional)').fill('Pendiente')
    await dialog.getByRole('button', { name: 'Añadir columna' }).click()
    await expect(page.locator('.tr').first()).toContainText('Pendiente')
    await expect(result).toHaveText('35.738 de 34.379.765 filas')
    await btn('Añadir').click()
    await btn('Añadir fila').click()
    await dialog.getByRole('spinbutton').fill('1')
    for (const [field, value] of [
      ['Pedido', 'PED-PRUEBA'],
      ['Ciudad', 'Madrid'],
      ['Estado', 'En tránsito'],
      ['Importe', '500,00'],
      ['Canal', 'Web'],
    ]) {
      await dialog.getByLabel(field, { exact: true }).fill(value)
    }
    await dialog.getByRole('button', { name: 'Añadir fila' }).click()
    await expect(result).toHaveText('35.739 de 34.379.766 filas')
    await expect(page.locator('.tr').first()).toContainText('PED-PRUEBA')
    await reopen()
    await dialog.getByText('Aplicar filtros').click()
    await expect(clock).toHaveAttribute('title', /34\.379\.766 filas evaluadas/, { timeout: 60000 })
    await expect(result).toHaveText('35.739 de 34.379.766 filas')
    await expect(page.locator('.tr').first()).toContainText('PED-PRUEBA')
    console.log('Cuatro condiciones tras insertar fila y columna', await clock.locator('b').innerText())
    await btn('Opciones de fila 1').click()
    await btn('Eliminar fila').click()
    await dialog.getByRole('button', { name: 'Eliminar fila' }).click()
    await expect(result).toHaveText('35.738 de 34.379.765 filas')
    await page.getByTitle(/Deshacer/).click()
    await expect(page.locator('.tr').first()).toContainText('PED-PRUEBA')
    await page.locator('.tr').first().getByText('Madrid', { exact: true }).click()
    await page.keyboard.press('Delete')
    await expect(result).toHaveText('35.738 de 34.379.766 filas')
    await expect(page.locator('.tr').first()).toContainText('Madrid')
    await expect(page.locator('[aria-selected="true"][role="gridcell"]')).toHaveCount(0)
    await page.keyboard.press('Delete')
    await expect(result).toHaveText('35.738 de 34.379.766 filas')
  })
}

test('inserta, edita y borra filas y datos con historial', async ({ page }) => {
  const btn = (name: string) => page.getByRole('button', { name, exact: true })
  const dlg = page.getByRole('dialog')
  await btn('Opciones de fila 1').click()
  await btn('Insertar fila encima').click()
  await expect(dlg.getByRole('spinbutton')).toHaveValue('1')
  const fields = dlg.locator('textarea')
  await fields.first().fill('PED-R1')
  await fields.nth(1).fill('2031-02-01')
  await page.screenshot({ path: '.build/insert-row.png' })
  await dlg.getByRole('button', { name: 'Añadir fila' }).click()
  await expect(page.locator('.tr').first()).toContainText('PED-R1')
  await expect(page.locator('.resultcount')).toHaveText('24.851 filas')
  await btn('Opciones de fila 1').click()
  await btn('Editar fila').click()
  await expect(fields.first()).toHaveValue('PED-R1')
  await fields.first().fill('PED-R2')
  await fields.nth(1).fill('2032-03-02')
  await btn('Guardar cambios').click()
  await expect(page.locator('.tr').first()).toContainText('PED-R2')
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.tr').first()).toContainText('PED-R1')
  await expect(page.locator('.tr').first()).toContainText('2031-02-01')
  await page.getByText('PED-R1', { exact: true }).click()
  await page.getByRole('grid').evaluate((grid) => {
    const clipboardData = new DataTransfer()
    clipboardData.setData('text/plain', 'PED-PEGADO\t2033-01-02\r\n')
    grid.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }))
  })
  await expect(page.locator('.tr').first()).toContainText('PED-PEGADO')
  await expect(page.locator('.tr').first()).toContainText('2033-01-02')
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.tr').first()).toContainText('2031-02-01')
  await page.getByText('PED-R1', { exact: true }).click()
  await page.keyboard.press('Delete')
  await expect(page.getByText('PED-R1', { exact: true })).toHaveCount(0)
  await page.getByTitle(/Deshacer/).click()
  await page.getByText('PED-R1', { exact: true }).click({ button: 'right' })
  await btn('Eliminar fila').click()
  await dlg.getByRole('button', { name: 'Eliminar fila' }).click()
  await expect(page.locator('.resultcount')).toHaveText('24.850 filas')
  await expect(page.locator('.tr').first()).toContainText('PED-34850')
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.tr').first()).toContainText('PED-R1')
  await btn('Rehacer').click()
  await expect(page.locator('.tr').first()).toContainText('PED-34850')
})

test('añade columnas, valida los nombres y mantiene los datos al deshacer', async ({ page }) => {
  const btn = (name: string) => page.getByRole('button', { name, exact: true })
  const dlg = page.getByRole('dialog')
  await btn('Añadir').click()
  await btn('Añadir columna').click()
  await dlg.getByLabel('Nombre de la columna').fill('Cliente')
  await dlg.getByRole('button', { name: 'Añadir columna' }).click()
  await expect(dlg.getByRole('alert')).toContainText('Ya hay')
  await dlg.getByLabel('Nombre de la columna').fill('Revisión')
  await dlg.getByLabel('Posición').selectOption('1')
  await dlg.getByLabel('Valor inicial (opcional)').fill('Sin revisar')
  await page.screenshot({ path: '.build/insert-column.png' })
  await dlg.getByRole('button', { name: 'Añadir columna' }).click()
  await expect(page.locator('.tr').first()).toContainText('Sin revisar')
  await page.getByText('Sin revisar', { exact: true }).first().dblclick()
  await page.getByLabel('Editar celda').fill('Listo')
  await page.getByLabel('Editar celda').press('Enter')
  await expect(page.locator('.tr').first()).toContainText('Listo')
  await btn('Revisión').click()
  await page.screenshot({ path: '.build/header-structure.png' })
  await btn('Eliminar columna').click()
  await dlg.getByRole('button', { name: 'Eliminar columna' }).click()
  await expect(btn('Revisión')).toHaveCount(0)
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.tr').first()).toContainText('Listo')
  await page.setViewportSize({ width: 800, height: 540 })
  await expect(btn('Añadir')).toBeInViewport({ ratio: 1 })
  await expect(page.getByTitle('Altura de filas')).toBeInViewport({ ratio: 1 })
  await btn('Añadir').click()
  await btn('Añadir fila').click()
  await expect(dlg.getByLabel('Revisión', { exact: true })).toHaveValue('Sin revisar')
  await dlg.getByRole('button', { name: 'Añadir fila' }).click()
  await expect(page.locator('.tr').last()).toContainText('Sin revisar')
  await expect(page.locator('.newrow')).toBeInViewport()
})

test('vista previa de un archivo nuevo con separador personalizado y cabecera', async ({ page }) => {
  writeFileSync(
    delimited,
    'Pedido<|>Ciudad<|>Nota\r\n1001<|>Madrid<|>"Entrega <|> mañana"\r\n1002<|>Vigo<|>"Dos\nlíneas"\r\n1003<|>Sevilla<|>En ruta\r\n',
  )
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  const dialog = page.getByRole('dialog')
  const sep = dialog.getByLabel('Separador', { exact: true })
  const apply = dialog.getByRole('button', { name: 'Abrir archivo' })
  await expect(dialog.locator('.previewsummary')).toContainText('Detectado')
  await sep.selectOption('custom')
  await expect(apply).toBeDisabled()
  const literal = dialog.getByLabel('Separador personalizado')
  await literal.fill('"')
  await expect(dialog.getByRole('alert')).toContainText('comillas')
  await expect(apply).toBeDisabled()
  await literal.fill('<')
  await literal.fill('<|>')
  await expect(dialog.locator('.widthtag')).toHaveText('3 columnas')
  await expect(dialog.getByRole('cell', { name: 'Entrega <|> mañana' })).toBeVisible()
  await expect(dialog.getByRole('columnheader', { name: 'Ciudad' })).toBeVisible()
  await page.screenshot({ path: '.build/preview-custom.png' })
  await dialog.getByLabel('Usar la primera fila como cabecera').uncheck()
  await expect(dialog.getByRole('columnheader', { name: 'Columna 2' })).toBeVisible()
  await expect(dialog.getByRole('cell', { name: 'Pedido' })).toBeVisible()
  await dialog.getByLabel('Usar la primera fila como cabecera').check()
  await expect(dialog.getByRole('columnheader', { name: 'Ciudad' })).toBeVisible()
  await apply.click()
  await expect(page.locator('.resultcount')).toHaveText('3 filas')
  await expect(page.locator('.tr').first()).toContainText('Entrega <|> mañana')
  await expect(page.locator('.separator-info')).toContainText('Personalizado (<|>)')
  await page.getByTitle('Cambiar opciones de lectura').click()
  await expect(literal).toHaveValue('<|>')
  await expect(dialog.locator('.widthtag')).toHaveText('3 columnas')
  await page.setViewportSize({ width: 800, height: 530 })
  await expect(dialog.getByRole('button', { name: 'Volver a leer' })).toBeInViewport()
  await page.screenshot({ path: '.build/preview-small.png' })
  await sep.selectOption('#')
  await expect(dialog.locator('.widthtag')).toHaveText('1 columna')
  await dialog.getByRole('button', { name: 'Cancelar' }).click()
  await expect(page.locator('.tr').first()).toContainText('Entrega <|> mañana')
})

test('vista previa de espacios, validación de cambios y relectura', async ({ page }) => {
  writeFileSync(delimited, 'id    ciudad    coste\n1   "Nueva York"  20\n2   Madrid 30\n')
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.locator('.previewsummary')).toContainText('Uno o más espacios')
  await expect(dialog.locator('.widthtag')).toHaveText('3 columnas')
  await dialog.getByRole('button', { name: 'Abrir archivo' }).click()
  await expect(page.locator('.resultcount')).toHaveText('2 filas')
  await page.getByText('Nueva York', { exact: true }).dblclick()
  await page.getByLabel('Editar celda').fill('A Coruña')
  await page.getByLabel('Editar celda').press('Enter')
  await expect(page.locator('.tr').first()).toContainText('A Coruña')
  await page.getByTitle('Cambiar opciones de lectura').click()
  await dialog.getByLabel('Separador', { exact: true }).selectOption(' ')
  await expect(dialog.locator('.readwarning')).toContainText('distinto número')
  await dialog.getByRole('button', { name: 'Volver a leer' }).click()
  await expect(dialog).toContainText('Descartar los cambios')
  await dialog.getByRole('button', { name: 'Cancelar' }).click()
  await expect(page.locator('.tr').first()).toContainText('A Coruña')
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.tr').first()).toContainText('Nueva York')
  await page.getByTitle('Cambiar opciones de lectura').click()
  await dialog.getByLabel('Separador', { exact: true }).selectOption(' ')
  await expect(dialog.locator('.widthtag')).toHaveText('9 columnas')
  await dialog.getByRole('button', { name: 'Volver a leer' }).click()
  await expect(page.locator('.separator-info')).toContainText('Espacio simple')
  await expect(page.locator('.titleblock')).toContainText('9 columnas')
})

test('la vista previa muestra todos los avisos aplicables a la vez', async ({ page }) => {
  writeFileSync(delimited, 'a;b\n1;2\n3;"' + 'x'.repeat(140_000) + '"\n')
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Separador', { exact: true }).selectOption('#')
  await expect(dialog.locator('.readwarning')).toHaveCount(2)
  await expect(dialog.locator('.readwarning').nth(0)).toContainText('una columna')
  await expect(dialog.locator('.readwarning').nth(1)).toContainText('128 KiB')
  await dialog.getByRole('button', { name: 'Cancelar' }).click()
})

test('estadísticas de columna, filtro desde top, opciones de guardado y Enter en vista previa', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Importe', exact: true }).click()
  await page.getByRole('button', { name: 'Estadísticas de columna' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog).toContainText('24.850 filas')
  await expect(dialog).toContainText('Suma')
  await expect(dialog).toContainText('Media')
  await dialog.getByRole('button', { name: 'Listo', exact: true }).click()

  await page.getByRole('button', { name: 'Ciudad', exact: true }).click()
  await page.getByRole('button', { name: 'Estadísticas de columna' }).click()
  await expect(dialog).toContainText('Valores más frecuentes')
  const firstTop = dialog.locator('.toprow').first()
  const city = await firstTop.locator('.ellipsis').innerText()
  await firstTop.click()
  await expect(page.locator('.resultcount')).toContainText('de 24.850')
  await expect(page.locator('.tr').first()).toContainText(city)

  await page.getByTitle('Columnas', { exact: true }).click()
  await page.locator('.columns').getByText('Cliente', { exact: true }).click()
  await page.getByTitle('Columnas', { exact: true }).click()
  await page.getByRole('button', { name: 'Guardar como' }).click()
  await expect(dialog).toContainText('Añadir BOM UTF-8')
  await expect(dialog).toContainText('Exportar solo las columnas visibles (7 de 8)')
  await dialog.getByRole('button', { name: 'Cancelar' }).click()

  writeFileSync(delimited, 'a%%b\n1%%2\n3%%4\n')
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  await dialog.getByLabel('Separador', { exact: true }).selectOption('custom')
  const literal = dialog.getByLabel('Separador personalizado')
  await literal.fill('%%')
  await expect(dialog.locator('.widthtag')).toHaveText('2 columnas')
  await literal.press('Enter')
  await expect(page.locator('.resultcount')).toHaveText('2 filas')
  await expect(page.locator('.separator-info')).toContainText('Personalizado (%%)')
})

test('vista previa y opciones de guardado para JSON anidado con límite de 3 niveles', async ({ page }) => {
  writeFileSync(
    delimited,
    JSON.stringify([
      {
        id: 1,
        cliente: { dir: { ciudad: 'Madrid', cp: { num: 28001 } } },
        tags: ['vip', 'web'],
      },
      {
        id: 2,
        cliente: { dir: { ciudad: 'Vigo', cp: { num: 36201 } } },
        tags: ['nuevo'],
      },
    ]),
  )
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.locator('.previewsummary')).toContainText('JSON · Aplanado')
  await expect(dialog.getByRole('columnheader', { name: 'cliente.dir.ciudad' })).toBeVisible()
  await expect(dialog.getByRole('cell', { name: '{"num":28001}' })).toBeVisible()

  await dialog.getByLabel('Aplanar objetos anidados (hasta 3 niveles)').uncheck()
  await expect(dialog.locator('.previewsummary')).toContainText('JSON · 1 nivel')
  await expect(dialog.getByRole('columnheader', { name: 'cliente' })).toBeVisible()

  await dialog.getByLabel('Aplanar objetos anidados (hasta 3 niveles)').check()
  await expect(dialog.getByRole('columnheader', { name: 'cliente.dir.ciudad' })).toBeVisible()
  await dialog.getByRole('button', { name: 'Abrir archivo' }).click()

  await expect(page.locator('.resultcount')).toHaveText('2 filas')
  await expect(page.locator('.separator-info')).toContainText('JSON · Aplanado')
  await page.getByRole('button', { name: 'Guardar como' }).click()
  const format = dialog.getByLabel('Formato', { exact: true })
  await expect(format).toHaveValue('json')
  await expect(dialog).not.toContainText('Añadir BOM UTF-8')
  await format.selectOption('csv')
  await expect(dialog).toContainText('Añadir BOM UTF-8')
  await format.selectOption('jsonl')
  await expect(dialog).not.toContainText('Añadir BOM UTF-8')
  await dialog.getByRole('button', { name: 'Cancelar' }).click()
})

test('cambia entre temas visuales y persiste el tema elegido', async ({ page }) => {
  const initialBg = await page.evaluate(() => getComputedStyle(document.documentElement).backgroundColor)
  await page.getByText('Preferencias', { exact: true }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: 'Papel', exact: true }).click()
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'paper')
  const paperBg = await page.evaluate(() => getComputedStyle(document.documentElement).backgroundColor)
  expect(paperBg).not.toBe(initialBg)

  await dialog.getByRole('button', { name: 'Noche nórdica', exact: true }).click()
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'nord')
  await expect(dialog.getByRole('button', { name: 'Noche nórdica', exact: true })).toHaveAttribute(
    'aria-pressed',
    'true',
  )

  await dialog.getByLabel('Apariencia').selectOption('midnight')
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'midnight')
  await dialog.getByText('Listo', { exact: true }).click()

  await page.reload()
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'midnight')
})

test('ordenación por varias columnas, fijar y reordenar columnas', async ({ page }) => {
  await page.getByRole('button', { name: 'Ordenar', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Columna', { exact: true }).selectOption({ label: 'Ciudad' })
  await dialog.getByLabel('Orden', { exact: true }).selectOption('asc')
  await dialog.getByRole('button', { name: 'Añadir criterio' }).click()
  await dialog.getByLabel('Columna 2', { exact: true }).selectOption({ label: 'Importe' })
  await dialog.getByLabel('Orden 2', { exact: true }).selectOption('desc')
  await dialog.getByRole('button', { name: 'Ordenar', exact: true }).click()

  await expect(page.locator('.activebar')).toContainText('Ciudad ↑ · Importe ↓')
  await expect(page.getByRole('columnheader', { name: /Ciudad/ }).locator('.sortorder')).toHaveText('1')
  await expect(page.getByRole('columnheader', { name: /Importe/ }).locator('.sortorder')).toHaveText('2')

  await page.getByRole('button', { name: 'Pedido', exact: true }).click()
  await page.getByRole('button', { name: 'Fijar hasta aquí' }).click()
  await expect(page.getByRole('columnheader', { name: /Pedido/ })).toHaveClass(/frozen/)

  await page.getByRole('button', { name: 'Fecha', exact: true }).click()
  await page.getByRole('button', { name: 'Mover a la derecha' }).click()
  const thirdHeader = page.getByRole('columnheader').nth(2)
  await expect(thirdHeader).toContainText('Fecha')
})

test('buscar y reemplazar con vista previa y deshacer atómico', async ({ page }) => {
  await page.getByRole('button', { name: 'Reemplazar', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Buscar', { exact: true }).fill('En tránsito')
  await dialog.getByLabel('Reemplazar por', { exact: true }).fill('En reparto')
  await dialog.getByLabel('Columna', { exact: true }).selectOption({ label: 'Estado' })
  await expect(dialog.locator('.replacepreview')).toContainText('coincidencias')
  await dialog.getByRole('button', { name: 'Reemplazar todo' }).click()
  await expect(page.locator('.toast')).toContainText('Reemplazadas')

  await page.getByLabel('Buscar en la tabla').fill('En reparto')
  await expect(page.locator('.resultcount')).toHaveText('5.878 de 24.850 filas')
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.resultcount')).toHaveText('0 de 24.850 filas')
})

test('selección de rango muestra resumen instantáneo en la barra inferior', async ({ page }) => {
  const firstAmount = page.locator('.tr').nth(0).locator('.td.number').nth(1)
  const thirdAmount = page.locator('.tr').nth(2).locator('.td.number').nth(1)
  await firstAmount.click()
  await thirdAmount.click({ modifiers: ['Shift'] })
  await expect(page.locator('.statusbar .selsummary')).toContainText('3 celdas')
  await expect(page.locator('.statusbar .selsummary')).toContainText('Suma')
  await expect(page.locator('.statusbar .selsummary')).toContainText('Media')
})

test('agrupar por calcula resumen y filtra al hacer clic', async ({ page }) => {
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Agrupar por…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Agrupar por', { exact: true }).selectOption({ label: 'Ciudad' })
  await dialog.getByLabel('Calcular sobre', { exact: true }).selectOption({ label: 'Importe' })
  await dialog.getByRole('button', { name: 'Calcular', exact: true }).click()
  const madridRow = dialog.locator('.grouptable tbody tr', { hasText: 'Madrid' }).first()
  await expect(madridRow).toBeVisible()
  await madridRow.click()
  await expect(page.locator('.activebar')).toContainText('Ciudad')
  await expect(page.locator('.activebar')).toContainText('Madrid')
})

test('duplicados previsualiza, filtra, elimina y deshace', async ({ page }) => {
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Buscar duplicados…' }).click()
  const dialog = page.getByRole('dialog')
  // Desmarcar Pedido (único) y marcar Estado (pocos grupos duplicados)
  await dialog.getByRole('button', { name: 'Ninguna', exact: true }).click()
  await dialog.locator('.dupcols label', { hasText: 'Ciudad' }).click()
  await dialog.getByRole('button', { name: 'Analizar', exact: true }).click()
  await expect(dialog.locator('.replacepreview')).toContainText('redundantes')

  await dialog.getByRole('button', { name: 'Ver duplicados en tabla' }).click()
  await expect(page.locator('.toast')).toContainText('Mostrando')

  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Buscar duplicados…' }).click()
  const dialog2 = page.getByRole('dialog')
  await dialog2.getByRole('button', { name: 'Ninguna', exact: true }).click()
  await dialog2.locator('.dupcols label', { hasText: 'Ciudad' }).click()
  await dialog2.getByRole('button', { name: 'Analizar', exact: true }).click()
  await dialog2.getByRole('button', { name: 'Eliminar duplicados' }).click()
  await expect(page.locator('.toast')).toContainText('Eliminadas')

  // Al deshacer se recuperan todas las filas originales
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.resultcount')).toHaveText('24.850 filas')
})

test('transformar columna previsualiza, aplica y deshace', async ({ page }) => {
  await page.getByRole('button', { name: 'Ciudad', exact: true }).click()
  await page.getByRole('button', { name: 'Transformar columna…' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.getByLabel('Columna', { exact: true })).toHaveValue(/\d+/)
  await dialog.getByLabel('Transformación', { exact: true }).selectOption('upper')
  await dialog.getByRole('button', { name: 'Previsualizar', exact: true }).click()
  await expect(dialog.locator('.replacepreview')).toContainText('Cambiarán')
  await dialog.getByRole('button', { name: 'Aplicar', exact: true }).click()
  await expect(page.locator('.toast')).toContainText('Transformadas')
  await expect(page.locator('.tr').first()).toContainText(
    /MADRID|BARCELONA|VALENCIA|SEVILLA|BILBAO|MÁLAGA|ZARAGOZA|VIGO/,
  )

  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.tr').first()).not.toContainText(
    /MADRID|BARCELONA|VALENCIA|SEVILLA|BILBAO|MÁLAGA|ZARAGOZA|VIGO/,
  )
})

test('vista previa y apertura de archivo .gz y opción de exportar a Excel (.xlsx)', async ({ page }) => {
  const { gzipSync } = await import('node:zlib')
  // Comprobar que el diálogo Guardar como incluye Excel (.xlsx)
  await page.getByRole('button', { name: 'Guardar como', exact: true }).click()
  const saveDlg = page.getByRole('dialog')
  await saveDlg.getByLabel('Formato', { exact: true }).selectOption('xlsx')
  await expect(saveDlg).toContainText('Excel (.xlsx)')
  await saveDlg.getByRole('button', { name: 'Cancelar', exact: true }).click()

  // Comprobar vista previa y apertura de archivo comprimido con gzip
  writeFileSync(delimited, gzipSync(Buffer.from('Ciudad;Importe\nMadrid;120,5\nVigo;80\n', 'utf8')))
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  const prevDlg = page.getByRole('dialog')
  await expect(prevDlg.locator('.previewsummary')).toContainText('GZ')
  await expect(prevDlg.locator('table')).toContainText('Madrid')
  await prevDlg.getByRole('button', { name: 'Abrir archivo', exact: true }).click()
  await expect(page.locator('.statusbar')).toContainText('GZ')
  await expect(page.locator('.resultcount')).toHaveText('2 filas')
})

test('copiar fila como JSON, Markdown y SQL INSERT escapa correctamente', async ({ page }) => {
  await mockClipboard(page)
  writeFileSync(delimited, 'Codigo;Nota;Precio\n08001;"O\'Brien | A";12,50\n')
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  await page.getByRole('dialog').getByRole('button', { name: 'Abrir archivo', exact: true }).click()
  await expect(page.locator('.resultcount')).toHaveText('1 filas')

  const rowBtn = page.locator('.tr .index .rowactions').first()
  await rowBtn.click()
  await page.getByRole('button', { name: 'Copiar como JSON', exact: true }).click()
  await expect(page.locator('.toast')).toContainText('JSON')

  await rowBtn.click()
  await page.getByRole('button', { name: 'Copiar como Markdown', exact: true }).click()
  await expect(page.locator('.toast')).toContainText('Markdown')

  await rowBtn.click()
  await page.getByRole('button', { name: 'Copiar como SQL INSERT', exact: true }).click()
  await expect(page.locator('.toast')).toContainText('SQL INSERT')

  const copied = await page.evaluate(() => (window as unknown as { __copied: string[] }).__copied)
  expect(copied).toHaveLength(3)
  const parsed = JSON.parse(copied[0])
  expect(parsed[0].Codigo).toBe('08001')
  expect(parsed[0].Precio).toBe(12.5)
  expect(copied[1]).toContain("O'Brien \\| A")
  expect(copied[2]).toContain("'08001'")
  expect(copied[2]).toContain("'O''Brien | A'")
  expect(copied[2]).toContain('12.5')
})

test('comparar dos archivos abiertos y lista de archivos recientes', async ({ page }) => {
  writeFileSync(delimited, 'Pedido;Ciudad;Importe\nPED-1;Madrid;100\nPED-2;Vigo;200\n')
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  await page.getByRole('dialog').getByRole('button', { name: 'Abrir archivo', exact: true }).click()
  await expect(page.locator('.recentlist')).toContainText('Separadores.dat')
  await expect(page.locator('.resultcount')).toHaveText('2 filas')

  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Comparar con otro archivo…', exact: true }).click()
  const dlg = page.getByRole('dialog')
  await dlg.getByLabel('Comparar con', { exact: true }).selectOption({ label: 'Pedidos.csv' })
  await dlg.getByRole('button', { name: 'Comparar', exact: true }).click()
  await expect(dlg.locator('.statsgrid')).toContainText('Añadidas')
  await expect(dlg.locator('.statsgrid')).toContainText('Modificadas')
  await dlg.getByRole('button', { name: 'Listo', exact: true }).click()
})

async function mockClipboard(page: import('@playwright/test').Page) {
  await page.evaluate(() => {
    const w = window as unknown as { __copied: string[] }
    w.__copied = []
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: {
        writeText: async (text: string) => {
          w.__copied.push(text)
        },
      },
    })
  })
  return () => page.evaluate(() => (window as unknown as { __copied: string[] }).__copied)
}

async function openTable(page: import('@playwright/test').Page, text: string) {
  writeFileSync(delimited, text)
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  await page.getByRole('dialog').getByRole('button', { name: 'Abrir archivo', exact: true }).click()
  await expect(page.locator('.recentlist')).toContainText('Separadores.dat')
}

async function dispatchCopy(page: import('@playwright/test').Page) {
  return page.getByRole('grid').evaluate((grid) => {
    const clipboardData = new DataTransfer()
    grid.dispatchEvent(new ClipboardEvent('copy', { bubbles: true, cancelable: true, clipboardData }))
    return clipboardData.getData('text/plain')
  })
}

test('copia íntegra de celdas largas y de un rango fuera de pantalla', async ({ page }) => {
  const copied = await mockClipboard(page)
  // Use Chromium's real ClipboardItem and its deferred Blob, without writing
  // to the system clipboard. Other tests cover the writeText fallback.
  await page.evaluate(() => {
    navigator.clipboard.write = async ([item]) => {
      const blob = await item.getType('text/plain')
      await navigator.clipboard.writeText(await blob.text())
    }
  })
  const long = 'a'.repeat(5000) + '\tfin'
  const table = ['id,texto,valor', '1,"' + long + '",9007199254740993']
  for (let i = 2; i <= 1000; i++) table.push(i + ',fila,0')
  await openTable(page, table.join('\n'))
  await expect(page.locator('.resultcount')).toHaveText('1.000 filas')
  const row = page.locator('.tr').first()
  await row.locator('.td').nth(1).click()
  await page.keyboard.press('Shift+ArrowRight')
  await dispatchCopy(page)
  await expect.poll(copied).toEqual(['"' + long + '"\t9007199254740993'])
  await row.locator('.rowactions').click()
  await page.getByRole('button', { name: 'Copiar como JSON' }).click()
  await expect.poll(async () => (await copied()).length).toBe(2)
  expect(JSON.parse((await copied())[1])).toEqual([{ texto: long, valor: '9007199254740993' }])
  await row.locator('.rowactions').click()
  await page.getByRole('button', { name: 'Copiar como SQL INSERT' }).click()
  await expect.poll(async () => (await copied())[2]).toContain("'9007199254740993'")
  await row.locator('.td').first().click()
  await page.keyboard.press('Shift+End')
  await expect(page.locator('.selsummary')).toContainText('Suma 500.500')
  await expect(page.locator('.selsummary')).not.toContainText('parcial')
  await dispatchCopy(page)
  const ids = Array.from({ length: 1000 }, (_, i) => i + 1)
  await expect.poll(async () => (await copied())[3]).toBe(ids.join('\n'))
  await page.locator('.tr').last().locator('.rowactions').click()
  await page.getByRole('button', { name: 'Copiar como JSON' }).click()
  await expect.poll(async () => (await copied()).length).toBe(5)
  expect(JSON.parse((await copied())[4])).toEqual(ids.map((id) => ({ id })))
})

test('avisa antes de copiar una selección que supera el límite', async ({ page }) => {
  const copied = await mockClipboard(page)
  await page.locator('.tr .td').first().click()
  await page.keyboard.press('Shift+End')
  await expect(page.locator('.selsummary')).toContainText('parcial')
  expect(await dispatchCopy(page)).toBe('')
  await expect(page.getByRole('alert')).toContainText('5.000 celdas')
  expect(await copied()).toEqual([])
})

test('copia JSON sin colisiones de cabecera y con identificadores exactos', async ({ page }) => {
  const copied = await mockClipboard(page)
  await openTable(page, 'id,id,id (2),__proto__\n1,2,3,9007199254740993\n')
  await page.locator('.rowactions').first().click()
  await page.getByRole('button', { name: 'Copiar como JSON' }).click()
  await expect.poll(async () => (await copied()).length).toBe(1)
  expect(JSON.parse((await copied())[0])).toEqual([
    { id: 1, 'id (3)': 2, 'id (2)': 3, ['__proto__']: '9007199254740993' },
  ])
})

test('selección del objeto JSON completo y exportación TSV explícita', async ({ page }) => {
  writeFileSync(delimited, '{"id":1,"productos":[{"x":3}],"moneda":"EUR"}')
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Formato', { exact: true }).selectOption('json_root')
  await expect(dialog.locator('table')).toContainText('moneda')
  await dialog.getByRole('button', { name: 'Abrir archivo', exact: true }).click()
  await expect(page.locator('.tr').first()).toContainText('EUR')
  await expect(page.locator('.tr').first()).toContainText('[{"x":3}]')
  await page.getByRole('button', { name: 'Guardar como', exact: true }).click()
  const format = dialog.getByLabel('Formato', { exact: true })
  await format.selectOption('tsv')
  await expect(format).toHaveValue('tsv')
})

test('al pulsar un grupo se respeta la distinción entre mayúsculas y minúsculas', async ({ page }) => {
  await openTable(page, 'clave,importe\nALFA,3\nalfa,5\nALFA,9\n')
  const filters = page.getByRole('dialog')
  await page.getByRole('button', { name: 'Filtros', exact: true }).click()
  await filters.getByLabel('Columna', { exact: true }).selectOption({ label: 'importe' })
  await filters.getByLabel('Valor', { exact: true }).fill('3')
  await filters.getByText('Añadir grupo').click()
  await filters.getByLabel('Combinar grupos').selectOption('any')
  await filters.getByLabel('Columna', { exact: true }).nth(1).selectOption({ label: 'importe' })
  await filters.getByLabel('Valor', { exact: true }).nth(1).fill('5')
  await filters.getByText('Aplicar filtros').click()
  await expect(page.locator('.resultcount')).toHaveText('2 de 3 filas')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Agrupar por…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Agrupar por', { exact: true }).selectOption({ label: 'clave' })
  await dialog.getByRole('button', { name: 'Calcular', exact: true }).click()
  await dialog.locator('.grouptable tbody tr', { hasText: /ALFA/ }).click()
  await expect(page.locator('.resultcount')).toHaveText('1 de 3 filas')
  await expect(page.locator('.tr').first()).toContainText('ALFA')
})

test('el TSV del comparador solo contiene las muestras del tipo elegido', async ({ page }) => {
  const copied = await mockClipboard(page)
  await openTable(page, 'Pedido;Ciudad\nPED-1;Vigo\nPED-2;Sevilla\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Comparar con otro archivo…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Comparar con', { exact: true }).selectOption({ label: 'Pedidos.csv' })
  await dialog.getByRole('button', { name: 'Comparar', exact: true }).click()
  await dialog.locator('.difffilters').getByText('Modificadas').click()
  await expect(dialog.locator('tbody tr')).toHaveCount(2)
  await dialog.getByRole('button', { name: 'Copiar TSV' }).click()
  await expect.poll(async () => (await copied()).length).toBe(1)
  const lines = (await copied())[0].split('\n')
  expect(lines).toHaveLength(3)
  expect(lines.slice(1).every((line) => line.startsWith('Modificada\t'))).toBe(true)
})

test('la vista temporal de duplicados permite recuperar la búsqueda y refinarla', async ({ page }) => {
  await openTable(page, 'clave,color\nA,rojo\nA,rojo2\nB,rojounico\nC,azul\n')
  const search = page.getByLabel('Buscar en la tabla')
  await search.fill('rojo')
  await expect(page.locator('.resultcount')).toHaveText('3 de 4 filas')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Buscar duplicados…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: 'Ninguna', exact: true }).click()
  await dialog.locator('.dupcols label', { hasText: 'clave' }).click()
  await dialog.getByRole('button', { name: 'Analizar', exact: true }).click()
  await dialog.getByRole('button', { name: 'Ver duplicados en tabla' }).click()
  await expect(page.locator('.resultcount')).toHaveText('2 de 4 filas')
  await page.getByTitle('Volver a la vista anterior').click()
  await expect(page.locator('.resultcount')).toHaveText('3 de 4 filas')
  await search.fill('rojounico')
  await expect(page.locator('.resultcount')).toHaveText('1 de 4 filas')
  await expect(page.locator('.tr').first()).toContainText('rojounico')
})

async function compareOrders(page: import('@playwright/test').Page) {
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Comparar con otro archivo…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Comparar con', { exact: true }).selectOption({ label: 'Pedidos.csv' })
  await dialog.getByLabel('Emparejar por', { exact: true }).selectOption({ label: 'Pedido' })
  return dialog
}

test('el modo en disco pagina, filtra fuera de la muestra y exporta el ámbito seleccionado', async ({
  page,
}) => {
  const copied = await mockClipboard(page)
  await openTable(page, 'Pedido;Ciudad\nPED-34850;CAMBIADA\nZZZ;Madrid\n')
  const dialog = await compareOrders(page)
  const mode = dialog.getByLabel('Modo de comparación')
  await expect(mode).toHaveValue('quick')
  await mode.selectOption('disk')
  await dialog.getByRole('button', { name: 'Comparar', exact: true }).click()
  const pager = dialog.locator('.diffpager')
  await expect(pager).toContainText('1–100 de 24.851')
  await expect(dialog.locator('tbody tr')).toHaveCount(100)
  await dialog.getByRole('button', { name: 'Página siguiente' }).click()
  await expect(pager).toContainText('101–200')
  await dialog.getByLabel('Página de diferencias').fill('249')
  await dialog.getByRole('button', { name: 'Ir', exact: true }).click()
  await expect(pager).toContainText('24.801–24.851')
  await expect(dialog.locator('tbody tr').last()).toContainText('ZZZ')
  await dialog.getByRole('button', { name: 'Exportar todo a TSV' }).click()
  await expect(dialog.getByRole('status')).toContainText('24.851 diferencias')
  await expect.poll(() => page.evaluate(() => (window as any).__diffSave.filter)).toBe('all')
  await dialog.locator('.difffilters').getByText('Eliminadas').click()
  await expect(pager).toContainText('1–1 de 1')
  await dialog.getByRole('button', { name: 'Copiar página TSV' }).click()
  await expect.poll(async () => (await copied())[0]).toContain('Eliminada\tZZZ')
  await dialog.getByRole('button', { name: 'Exportar filtro a TSV' }).click()
  await expect.poll(() => page.evaluate(() => (window as any).__diffSave.filter)).toBe('removed')
  await dialog.locator('.difffilters').getByText('Modificadas').click()
  await expect(dialog.locator('tbody')).toContainText('CAMBIADA')
  await dialog.getByRole('button', { name: 'Listo' }).click()
  await expect(dialog).toHaveCount(0)
})

test('elige el modo en disco automáticamente por encima de 200.000 filas', async ({ page }) => {
  await openTable(page, 'Pedido;Ciudad\n' + 'ZZZ;Vigo\n'.repeat(200001))
  await expect(page.locator('.resultcount')).toHaveText('200.001 filas')
  const dialog = await compareOrders(page)
  await expect(dialog.getByLabel('Modo de comparación')).toHaveValue('disk')
  await dialog.getByRole('button', { name: 'Comparar', exact: true }).click()
  await expect(dialog.locator('.statsgrid')).toContainText('200.001', { timeout: 15000 })
  await dialog.locator('.difffilters').getByText('Eliminadas').click()
  await expect(dialog.locator('.diffpager')).toContainText('1–100 de 200.001')
  await dialog.getByLabel('Página de diferencias').fill('2001')
  await dialog.getByRole('button', { name: 'Ir', exact: true }).click()
  await expect(dialog.locator('tbody tr')).toHaveCount(1)
  await expect(dialog.locator('tbody')).toContainText('ZZZ (#200001)')
  await page.setViewportSize({ width: 840, height: 600 })
  await expect(dialog.getByRole('button', { name: 'Listo' })).toBeInViewport()
  await expect(dialog.locator('tbody tr')).toBeInViewport()
  await page.screenshot({ path: '.build/diff-disk.png' })
})

test('diff avanzado permite emparejar, excluir y recuperar una configuración local', async ({ page }) => {
  await openTable(page, 'Pedido;Lugar;Ignorada\nPED-34850;Ficticia;X\n')
  const dialog = await compareOrders(page)
  await dialog.getByLabel('Modo de comparación').selectOption('disk')
  await dialog.locator('summary').click()
  const option = await dialog
    .getByLabel('Emparejar Lugar')
    .locator('option')
    .filter({ hasText: 'Ciudad' })
    .getAttribute('value')
  await dialog.getByLabel('Emparejar Lugar').selectOption(option!)
  await dialog.getByLabel('Clave Lugar').check()
  await dialog.getByLabel('Ignorar acentos').check()
  await dialog.getByLabel('Tolerancia absoluta').fill('0,05')
  await dialog.getByLabel('Nombre de configuración').fill('Cruce local')
  await dialog.getByRole('button', { name: 'Guardar', exact: true }).click()
  await dialog.getByRole('button', { name: 'Excluir todas' }).click()
  await dialog.getByLabel('Configuraciones de comparación').selectOption({ label: 'Cruce local' })
  await expect(dialog.getByLabel('Clave Lugar')).toBeChecked()
  await expect(dialog.getByLabel('Tolerancia absoluta')).toHaveValue('0,05')
  await dialog.getByLabel('Clave Lugar').uncheck()
  await dialog.getByRole('button', { name: 'Comparar', exact: true }).click()
  await dialog.locator('.difffilters').getByText('Modificadas').click()
  await expect(dialog.locator('.oldvalue')).toContainText('Ficticia')
  await expect(dialog.locator('.newvalue')).toContainText('Ciudad')
  await dialog.getByRole('button', { name: 'Ver fila', exact: true }).click()
  await expect(dialog.locator('.pairline')).toHaveCount(2)
  await dialog.getByRole('button', { name: /Guardar plan de conciliación/ }).click()
  await expect.poll(() => page.evaluate(() => (window as any).__diffSave.patch)).toBe(true)
  await page.screenshot({ path: '.build/compare-advanced.png' })
})

test('comparación visual resalta tramos, lista columnas excluidas y salta a la fila', async ({ page }) => {
  await openTable(page, 'Pedido;Ciudad;Importe\nPED-34850;Madriz;100\n')
  const dialog = await compareOrders(page)
  await dialog.locator('summary').click()
  await dialog.getByLabel('Emparejar Importe').selectOption('-1')
  await dialog.getByRole('button', { name: 'Comparar', exact: true }).click()
  await expect(dialog).toContainText('Excluidas: Importe.')
  await dialog.locator('.difffilters').getByText('Modificadas').click()
  await expect(dialog.locator('del.diffdel')).toHaveText('z')
  await expect(dialog.locator('ins.diffins')).toHaveText('d')
  await dialog.getByRole('button', { name: 'B 1', exact: true }).click()
  await expect(dialog).toHaveCount(0)
  await expect(page.locator('.filename h1')).toHaveText('Pedidos.csv')
  await expect(page.locator('.statusbar')).toContainText('Fila 1')
})

test('JOIN previsualiza coincidencias y envía las opciones al guardar', async ({ page }) => {
  await openTable(page, 'Pedido;Nota\nPED-34850;VIP\nNO-EXISTE;Otro\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Combinar (JOIN)…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Unir con').selectOption({ label: 'Pedidos.csv' })
  await dialog.getByLabel('Tipo de JOIN').selectOption('left')
  await dialog.getByRole('button', { name: 'Vista previa', exact: true }).click()
  await expect(dialog.locator('.statcard').nth(0)).toContainText('2')
  await expect(dialog.locator('.statcard').nth(1)).toContainText('1')
  await expect(dialog.locator('.statcard').nth(2)).toContainText('1')
  await expect(dialog.locator('.previewtable tbody')).toContainText('PED-34850')
  await dialog.getByLabel('Abrir resultado en una pestaña nueva').uncheck()
  await dialog.getByRole('button', { name: 'Guardar JOIN…' }).click()
  await expect.poll(() => page.evaluate(() => (window as any).__joinSave?.options?.kind)).toBe('left')
  await expect(dialog).toContainText('Union_JOIN.csv')
})

test('unir archivos muestra columnas omitidas en intersección y guarda con opciones', async ({
  page,
}) => {
  await openTable(page, 'Pedido;Ciudad;ExtraLocal\nPED-34850;Madrid;X\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Unir archivos…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Modo de columnas').selectOption('intersection')
  await dialog.getByLabel('Columna de archivo origen').fill('_origen')
  await dialog.getByLabel('Eliminar filas duplicadas exactas').check()
  await dialog.getByRole('button', { name: 'Vista previa', exact: true }).click()
  await expect(dialog).toContainText('Columnas omitidas')
  await expect(dialog).toContainText('ExtraLocal')
  await expect(dialog.locator('.previewtable thead')).toContainText('_origen')
  await dialog.getByLabel('Abrir resultado en una pestaña nueva').uncheck()
  await dialog.getByRole('button', { name: 'Guardar unión…' }).click()
  await expect.poll(() => page.evaluate(() => (window as any).__concatSave?.options?.mode)).toBe(
    'intersection',
  )
  await expect(dialog).toContainText('Union.csv')
})

test('dividir archivo previsualiza por columna y por filas antes de guardar', async ({ page }) => {
  await openTable(page, 'Grupo;Valor\nMadrid;1\nVigo;2\nMadrid;3\nSevilla;4\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Dividir archivo…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Criterio de división').selectOption('by_column')
  await dialog.getByRole('button', { name: 'Vista previa', exact: true }).click()
  await expect(dialog.locator('.statcard').first()).toContainText('3')
  await expect(dialog.locator('tbody')).toContainText('Madrid')
  await dialog.getByLabel('Criterio de división').selectOption('by_rows')
  await dialog.getByLabel('Filas por archivo').fill('2')
  await dialog.getByRole('button', { name: 'Vista previa', exact: true }).click()
  await expect(dialog.locator('.statcard').first()).toContainText('2')
  await dialog.getByRole('button', { name: 'Elegir carpeta y dividir…' }).click()
  await expect.poll(() => page.evaluate(() => (window as any).__splitSave?.options?.mode)).toBe(
    'by_rows',
  )
  await expect(dialog).toContainText('/tmp/salida')
})

test('auditoría de calidad perfila anomalías, salta a la fila y exporta', async ({ page }) => {
  await openTable(page, 'Id;Email;Nota\n1;ok@ejemplo.com;bien\n2;malo;" con espacio "\n3;;\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Auditoría y calidad…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: 'Analizar calidad' }).click()
  await expect(dialog.locator('.healthcard')).toContainText('/ 100')
  await expect(dialog.locator('.audittable')).toContainText('1 espacios')
  await dialog.getByRole('button', { name: 'Exportar CSV' }).click()
  await expect.poll(() => page.evaluate(() => (window as any).__auditSave?.format)).toBe('csv')
  await expect(dialog).toContainText('Auditoria_Calidad.csv')
  await dialog.getByRole('button', { name: 'Ejemplos' }).first().click()
  await dialog.getByRole('button', { name: 'Fila 2' }).first().click()
  await expect(dialog).toHaveCount(0)
  await expect(page.locator('.tr').nth(1).locator('[aria-selected="true"]')).toBeVisible()
})

test('reglas de validación detectan incidencias, guardan perfil y exportan', async ({ page }) => {
  await openTable(page, 'Estado;Importe\nOK;10\nBAD;20\n;30\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Auditoría y calidad…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('tab', { name: 'Reglas de validación' }).click()
  await dialog.getByLabel('Regla 1', { exact: true }).selectOption('allowed_values')
  await dialog.getByLabel('Valores regla 1').fill('OK|PENDIENTE')
  await dialog.getByLabel('Nombre del perfil').fill('Control estado')
  await dialog.getByRole('button', { name: 'Guardar perfil' }).click()
  await expect(dialog).toContainText('Perfil guardado')
  await dialog.getByRole('button', { name: 'Validar datos' }).click()
  await expect(dialog.locator('.statcard').nth(1)).toContainText('1')
  await dialog.getByRole('button', { name: 'Exportar incidencias JSON' }).click()
  await expect.poll(() => page.evaluate(() => (window as any).__validationSave?.format)).toBe('json')
  await expect(dialog).toContainText('Incidencias_Validacion.json')
})

test('fórmula crea columna calculada con vista previa y deshacer atómico', async ({ page }) => {
  await openTable(page, 'Precio;Cantidad\n10.5;2\n20;3\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Fórmulas y columnas…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Expresión de fórmula').fill('[Precio] * [Cantidad]')
  await dialog.getByLabel('Nombre de la nueva columna').fill('Total')
  await dialog.getByRole('button', { name: 'Vista previa', exact: true }).click()
  await expect(dialog.locator('.previewtable tbody')).toContainText('21')
  await expect(dialog.locator('.previewtable tbody')).toContainText('60')
  await dialog.getByRole('button', { name: 'Aplicar fórmula' }).click()
  await expect(dialog).toHaveCount(0)
  await expect(page.locator('.thead')).toContainText('Total')
  await expect(page.locator('.tr').first()).toContainText('21')
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.thead')).not.toContainText('Total')
})

test('dividir columna y rellenar huecos funcionan desde Fórmulas y columnas', async ({ page }) => {
  await openTable(page, 'Nombre;Grupo\nAna Pérez;A\nLuis Gómez;\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Fórmulas y columnas…' }).click()
  let dialog = page.getByRole('dialog')
  await dialog.getByRole('tab', { name: 'Dividir columna' }).click()
  await dialog.getByLabel('Prefijo de columnas').fill('N')
  await dialog.getByRole('button', { name: 'Vista previa', exact: true }).click()
  await expect(dialog.locator('.previewtable thead')).toContainText('N_1')
  await dialog.getByRole('button', { name: 'Dividir columna', exact: true }).click()
  await expect(dialog).toHaveCount(0)
  await expect(page.locator('.thead')).toContainText('N_1')
  await expect(page.locator('.thead')).toContainText('N_2')

  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Fórmulas y columnas…' }).click()
  dialog = page.getByRole('dialog')
  await dialog.getByRole('tab', { name: 'Rellenar huecos' }).click()
  await dialog.getByLabel('Columna a rellenar').selectOption({ label: 'Grupo' })
  await dialog.getByRole('button', { name: 'Rellenar huecos', exact: true }).click()
  await expect(dialog).toHaveCount(0)
  await expect(page.locator('.tr').nth(1)).toContainText('A')
})

test('receta multi-paso valida, ejecuta y se deshace en un solo clic', async ({ page }) => {
  await openTable(page, 'Nombre;Precio\n"  ana  ";10\nluis;20\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Automatización y recetas…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Nombre de la receta').fill('Mi receta')
  await dialog.getByRole('button', { name: 'Añadir paso' }).click()
  await dialog.getByLabel('Tipo de paso a añadir').selectOption('formula')
  await dialog.getByRole('button', { name: 'Añadir paso' }).click()
  await dialog.getByLabel('Expresión paso 2').fill('[Precio] * 2')
  await dialog.getByLabel('Nueva columna paso 2').fill('Doble')
  await dialog.getByRole('button', { name: 'Guardar', exact: true }).click()
  await expect(dialog).toContainText('Receta guardada')
  await dialog.getByRole('button', { name: 'Validar receta' }).click()
  await expect(dialog).toContainText('Receta válida (2 pasos)')
  await dialog.getByRole('button', { name: 'Ejecutar en archivo actual' }).click()
  await expect(dialog).toContainText('Transformadas')
  await dialog.getByRole('button', { name: 'Cerrar', exact: true }).last().click()
  await expect(page.locator('.thead')).toContainText('Doble')
  await expect(page.locator('.tr').first()).toContainText('20')
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.thead')).not.toContainText('Doble')
})

test('receta exporta JSON y ejecuta lote sobre archivos abiertos', async ({ page }) => {
  await openTable(page, 'Nombre;Precio\nana;10\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Automatización y recetas…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: 'Añadir paso' }).click()
  await dialog.getByRole('button', { name: 'Exportar JSON…' }).click()
  await expect(dialog).toContainText('/tmp/receta.json')
  await dialog.getByRole('tab', { name: 'Ejecutar en lote' }).click()
  await dialog.getByRole('button', { name: /Usar archivos abiertos/ }).click()
  await dialog.getByRole('button', { name: 'Elegir carpeta y ejecutar lote…' }).click()
  await expect(dialog).toContainText('Separadores_procesado.csv')
  await expect(dialog).toContainText('1 OK, 0 con error')
})

test('tabla dinámica 2D calcula totales, exporta CSV y filtra al hacer clic', async ({ page }) => {
  await openTable(page, 'Ciudad;Estado;Importe\nMadrid;OK;100\nMadrid;Pendiente;50\nVigo;OK;200\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Tablas dinámicas y gráficos…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Columna de columnas').selectOption({ label: 'Estado' })
  await dialog.getByLabel('Agregación').selectOption('sum')
  await dialog.getByLabel('Columna de valores').selectOption({ label: 'Importe' })
  await dialog.getByRole('button', { name: 'Calcular tabla' }).click()
  await expect(dialog.locator('.pivottable tfoot')).toContainText('350')
  await dialog.getByRole('button', { name: 'Exportar CSV' }).click()
  await expect(dialog).toContainText('Tabla_Dinamica.csv')
  await dialog.locator('.pivottable tbody button').first().click()
  await expect(dialog).toHaveCount(0)
  await expect(page.locator('.resultcount')).toContainText('de 3 filas')
})

test('gráficos SVG dibujan barras, histograma y dispersión con exportación SVG', async ({ page }) => {
  await openTable(page, 'Cat;X;Y\nA;1;2\nB;2;4\nC;3;6\nD;4;8\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Tablas dinámicas y gráficos…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('tab', { name: 'Gráficos' }).click()
  await dialog.getByRole('button', { name: 'Generar gráfico' }).click()
  await expect(dialog.locator('svg.chartsvg rect').first()).toBeVisible()
  await dialog.getByRole('button', { name: 'Exportar SVG…' }).click()
  await expect(dialog).toContainText('/tmp/Grafico_bar.svg')
  await dialog.getByLabel('Tipo de gráfico').selectOption('scatter')
  await dialog.getByLabel('Eje X').selectOption({ label: 'X' })
  await dialog.getByLabel('Eje Y').selectOption({ label: 'Y' })
  await dialog.getByRole('button', { name: 'Generar gráfico' }).click()
  await expect(dialog).toContainText('1.000')
})

test('consola SQL ejecuta GROUP BY / ORDER BY, exporta y guarda historial', async ({ page }) => {
  await openTable(page, 'Ciudad;Importe\nMadrid;100\nMadrid;50\nVigo;200\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Consola SQL…' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.getByLabel('Tablas disponibles')).toContainText('separadores')
  const editor = dialog.getByLabel('Editor SQL')
  await editor.fill(
    'SELECT Ciudad, SUM(Importe) AS total FROM separadores GROUP BY Ciudad ORDER BY total DESC',
  )
  await dialog.getByRole('button', { name: 'Ejecutar', exact: true }).click()
  await expect(dialog.locator('.grouptable tbody tr')).toHaveCount(2)
  await expect(dialog.locator('.grouptable tbody tr').first()).toContainText('Vigo')
  await expect(dialog.locator('.grouptable tbody tr').first()).toContainText('200')
  await dialog.getByRole('button', { name: 'Exportar CSV' }).click()
  await expect(dialog).toContainText('/tmp/Resultado_SQL.csv')
  await dialog.getByRole('button', { name: 'Exportar JSON' }).click()
  await expect(dialog).toContainText('/tmp/Resultado_SQL.json')
  await expect(dialog.getByLabel('Historial SQL')).toBeVisible()
})

test('consola SQL permite JOIN entre dos pestañas abiertas', async ({ page }) => {
  await openTable(page, 'Pedido;Nota\nPED-34850;VIP\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Consola SQL…' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.getByLabel('Tablas disponibles')).toContainText('pedidos')
  await dialog
    .getByLabel('Editor SQL')
    .fill(
      'SELECT s.Pedido, s.Nota, p.Ciudad FROM separadores s INNER JOIN pedidos p ON s.Pedido = p.Pedido',
    )
  await dialog.getByRole('button', { name: 'Ejecutar', exact: true }).click()
  await expect(dialog.locator('.grouptable tbody tr')).toHaveCount(1)
  await expect(dialog.locator('.grouptable tbody tr').first()).toContainText('VIP')
  await expect(dialog.locator('.grouptable tbody tr').first()).toContainText('Madrid')
})

test('consola SQL pagina resultados y receta permite escribir comas en deduplicar', async ({
  page,
}) => {
  // SQL client pagination over 120 rows (page size 100 -> 100 then 20).
  const rows = Array.from({ length: 120 }, (_, i) => `${i + 1};C${i % 3}`).join('\n')
  await openTable(page, `Id;Grupo\n${rows}\n`)
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Consola SQL…' }).click()
  const sqlDlg = page.getByRole('dialog')
  await sqlDlg.getByLabel('Editor SQL').fill('SELECT * FROM separadores')
  await sqlDlg.getByRole('button', { name: 'Ejecutar', exact: true }).click()
  await expect(sqlDlg.locator('.grouptable tbody tr')).toHaveCount(100)
  await sqlDlg.getByRole('button', { name: 'Siguiente', exact: true }).click()
  await expect(sqlDlg.locator('.grouptable tbody tr')).toHaveCount(20)
  await sqlDlg.getByRole('button', { name: 'Cerrar', exact: true }).last().click()

  // Typing comma and space in RecipeDialog deduplicate input must not strip keystrokes.
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Automatización y recetas…' }).click()
  const recDlg = page.getByRole('dialog')
  await recDlg.getByLabel('Tipo de paso a añadir').selectOption('deduplicate')
  await recDlg.getByRole('button', { name: 'Añadir paso' }).click()
  const colsInput = recDlg.getByPlaceholder('Columnas clave separadas por coma')
  await colsInput.fill('Id, Grupo')
  await expect(colsInput).toHaveValue('Id, Grupo')
})
